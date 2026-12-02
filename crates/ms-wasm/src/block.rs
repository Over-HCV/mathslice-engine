//! Un bloque de líneas con definiciones: `f(x) := … \\ \frac{d}{dx}f(x)`.
//!
//! Cada línea produce **un documento**, y las definiciones de las anteriores
//! viajan en el [`Environment`]. Ningún fallo de una línea tumba las demás: una
//! línea mal escrita sale con su error y la siguiente se resuelve igual.

use ms_assume::Assumptions;
use ms_core::{Arena, ExprId, Head};
use ms_parse::parse_with_functions;
use ms_rules::{DEFAULT_BUDGET, RULES, rewrite};
use ms_serialize::{
    EngineError, InputDoc, ResultDoc, ResultKind, ResultValue, TraceStep, Verification, to_json,
    to_latex,
};

use crate::definitions::{
    Environment, UNFOLD_RULE_ID, Unfolded, Unfolding, declaration_of,
    undefined_function,
};
use crate::{failed, parse_error, rule_error, solve_parsed};

/// El separador de líneas de un bloque LaTeX.
const LINE_BREAK: &str = "\\\\";
const BEGIN_COMMAND: &str = "begin";
const END_COMMAND: &str = "end";
const SERIALIZATION_ERROR_KIND: &str = "serialization";
const UNDEFINED_FUNCTION_ERROR_KIND: &str = "undefined-function";
const MALFORMED_DEFINITION_ERROR_KIND: &str = "malformed-definition";

/// Resuelve cada línea del bloque, en orden, con un único entorno.
pub fn solve_block_documents(latex: &str) -> Vec<ResultDoc> {
    let mut arena = Arena::new();
    let mut environment = Environment::default();

    split_block(latex)
        .into_iter()
        .map(|line| solve_line(&mut arena, &mut environment, line))
        .collect()
}

/// Parte por `\\` **solo a profundidad 0**: fuera de llaves y fuera de
/// `\begin…\end`, donde las matrices usan `\\` para separar sus filas. Las
/// líneas vacías no producen documento.
///
/// Un `\{` o un `\}` escapado no abre ni cierra nada: es el conjunto de
/// soluciones, no un grupo. Un cierre de más no baja de cero: un bloque mal
/// escrito no puede dejar la cuenta en negativo y volver a partir donde no debe.
pub(crate) fn split_block(latex: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut line_start = 0;
    let mut brace_depth = 0usize;
    let mut environment_depth = 0usize;
    let mut position = 0;

    while position < latex.len() {
        let rest = &latex[position..];

        if rest.starts_with(LINE_BREAK) {
            if brace_depth == 0 && environment_depth == 0 {
                lines.push(&latex[line_start..position]);
                line_start = position + LINE_BREAK.len();
            }
            position += LINE_BREAK.len();
            continue;
        }

        if let Some(command) = rest.strip_prefix('\\') {
            let name: String = command
                .chars()
                .take_while(char::is_ascii_alphabetic)
                .collect();
            match name.as_str() {
                BEGIN_COMMAND => environment_depth += 1,
                END_COMMAND => environment_depth = environment_depth.saturating_sub(1),
                _ => {}
            }
            // La barra y lo que escapa: el nombre del comando, o un solo
            // carácter si no es una letra (`\{`, `\%`).
            let escaped = if name.is_empty() {
                command.chars().next().map_or(0, char::len_utf8)
            } else {
                name.len()
            };
            position += 1 + escaped;
            continue;
        }

        let character = rest.chars().next().map_or(1, |character| {
            match character {
                '{' => brace_depth += 1,
                '}' => brace_depth = brace_depth.saturating_sub(1),
                _ => {}
            }
            character.len_utf8()
        });
        position += character;
    }
    lines.push(&latex[line_start..]);

    lines
        .into_iter()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

/// Una línea: o define (`:=`) o se resuelve con lo definido antes.
pub(crate) fn solve_line(
    arena: &mut Arena,
    environment: &mut Environment,
    latex: &str,
) -> ResultDoc {
    let functions = environment.function_names(arena);
    let parsed = match parse_with_functions(arena, latex, &functions) {
        Ok(parsed) => parsed,
        Err(error) => return failed(latex, None, parse_error(&error)),
    };
    let input_expr = to_json(arena, parsed).ok();

    if arena.head_of(parsed) == Some(Head::Define) {
        return define_line(arena, environment, latex, input_expr, parsed);
    }

    // Se despliega **antes** de reescribir: el primer paso de la línea es
    // decir de dónde sale cada nombre, y lo que se reescribe y se verifica es
    // ya la expresión sin ellos.
    let unfolded = match unfold_line(arena, environment, parsed, None) {
        Ok(unfolded) => unfolded,
        Err(error) => return failed(latex, input_expr, error),
    };
    let preamble = match unfold_steps(arena, &unfolded.steps, |_, id| id) {
        Ok(steps) => steps,
        Err(error) => return failed(latex, input_expr, error),
    };
    solve_parsed(arena, latex, input_expr, unfolded.expression, preamble)
}

/// Despliega y exige que no quede ninguna función sin definición.
///
/// **Una función que el motor no conoce no se evalúa.** El parser solo produce
/// `UserFn` para nombres definidos antes, así que esto es la red: un árbol
/// construido de otra forma no llega al reescritor con una función dentro, que
/// ni sabría derivar ni el verificador sabría comprobar.
fn unfold_line(
    arena: &mut Arena,
    environment: &Environment,
    expression: ExprId,
    protected: Option<ms_core::SymId>,
) -> Result<Unfolded, EngineError> {
    let unfolded = environment.unfold(arena, expression, protected)?;

    if let Some(function) = undefined_function(arena, unfolded.expression) {
        let name = arena.symbol_name(function).unwrap_or_default();
        return Err(EngineError {
            kind: UNDEFINED_FUNCTION_ERROR_KIND.to_owned(),
            message: format!(
                "La función «{name}» no está definida, y el motor no evalúa lo que no conoce: \
                 defínela antes con «{name}(x) := …»"
            ),
            span: None,
        });
    }
    Ok(unfolded)
}

/// `a := 2` o `f(x) := …`: se despliega lo que el cuerpo use, se guarda cerrado
/// y la línea devuelve la definición como resultado.
fn define_line(
    arena: &mut Arena,
    environment: &mut Environment,
    latex: &str,
    input_expr: Option<serde_json::Value>,
    parsed: ExprId,
) -> ResultDoc {
    let Some(declaration) = declaration_of(arena, parsed) else {
        return failed(
            latex,
            input_expr,
            EngineError {
                kind: MALFORMED_DEFINITION_ERROR_KIND.to_owned(),
                message: "Esta definición no tiene la forma «nombre := cuerpo»".to_owned(),
                span: None,
            },
        );
    };

    if let Err(error) = environment.check_not_free_in_bodies(arena, declaration.name) {
        return failed(latex, input_expr, error);
    }
    let unfolded = match unfold_line(arena, environment, declaration.body, declaration.parameter) {
        Ok(unfolded) => unfolded,
        Err(error) => return failed(latex, input_expr, error),
    };

    // Un cuerpo que el reescritor no puede ni leer (`\frac{1}{0}`) no es una
    // definición: se rechaza al definirla y no cada vez que se use.
    if let Err(error) = rewrite(
        arena,
        unfolded.expression,
        RULES,
        &Assumptions::new(),
        DEFAULT_BUDGET,
    ) {
        return failed(latex, input_expr, rule_error(&error));
    }

    // Los pasos hablan de la línea entera, no solo del cuerpo: `before` y
    // `after` son fotos del árbol, como en todo paso de traza.
    let trace = unfold_steps(arena, &unfolded.steps, |arena, body| {
        arena
            .app(Head::Define, &[declaration.target, body])
            .unwrap_or(body)
    });
    let trace = match trace {
        Ok(trace) => trace,
        Err(error) => return failed(latex, input_expr, error),
    };

    // Se muestra lo que escribió el usuario, no el cuerpo desplegado: `f(x) := x y`
    // con `y := 3` se leería `x3`, que no es nada. Lo desplegado queda dentro.
    let result = match definition_result(arena, parsed) {
        Ok(result) => result,
        Err(error) => return failed(latex, input_expr, error),
    };
    environment.define(&declaration, &unfolded);

    ResultDoc {
        input: InputDoc {
            latex: latex.to_owned(),
            expr: input_expr,
        },
        result: Some(result),
        // Una definición no es un valor: no hay nada de lo que afirmar hechos
        // ni nada que verificar. «Sin verificar» es la afirmación honesta.
        facts: Vec::new(),
        trace,
        verification: Verification::none(),
        error: None,
        timing_ms: 0.0,
    }
}

fn definition_result(arena: &Arena, defined: ExprId) -> Result<ResultValue, EngineError> {
    let (Ok(expr), Ok(latex)) = (to_json(arena, defined), to_latex(arena, defined)) else {
        return Err(serialization_error());
    };
    Ok(ResultValue {
        kind: ResultKind::Definition,
        expr,
        latex,
        numeric: None,
    })
}

/// Un paso de traza por nombre desplegado. `wrap` convierte lo que se sustituyó
/// en el árbol que se muestra: la expresión misma en una línea corriente, la
/// definición entera en una definición.
fn unfold_steps(
    arena: &mut Arena,
    unfoldings: &[Unfolding],
    wrap: impl Fn(&mut Arena, ExprId) -> ExprId,
) -> Result<Vec<TraceStep>, EngineError> {
    let mut steps = Vec::with_capacity(unfoldings.len());
    for unfolding in unfoldings {
        let before = wrap(arena, unfolding.before);
        let after = wrap(arena, unfolding.after);

        let (Ok(before_json), Ok(before_latex), Ok(after_json), Ok(after_latex)) = (
            to_json(arena, before),
            to_latex(arena, before),
            to_json(arena, after),
            to_latex(arena, after),
        ) else {
            return Err(serialization_error());
        };
        steps.push(TraceStep {
            rule: UNFOLD_RULE_ID.to_owned(),
            title: format!("Sustituimos la definición de {}", unfolding.name),
            before: before_json,
            before_latex,
            after: after_json,
            after_latex,
            // Una definición puede aparecer varias veces: no hay un solo sitio
            // que señalar, y vacío significa «en toda la expresión».
            path: Vec::new(),
            // Desplegar es definicional: no hay teorema que lo respalde porque
            // no hay igualdad que demostrar.
            soundness: None,
        });
    }
    Ok(steps)
}

fn serialization_error() -> EngineError {
    EngineError {
        kind: SERIALIZATION_ERROR_KIND.to_owned(),
        message: "No se pudo serializar el resultado".to_owned(),
        span: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_splits_at_depth_zero_and_drops_empty_lines() {
        assert_eq!(split_block("a := 2 \\\\ a + 1 \\\\ "), vec!["a := 2", "a + 1"]);
        assert_eq!(split_block("\\\\ \\\\"), Vec::<&str>::new());
    }

    #[test]
    fn a_row_break_inside_braces_or_an_environment_does_not_split() {
        assert_eq!(
            split_block("\\frac{1 \\\\ 2}{3} \\\\ x"),
            vec!["\\frac{1 \\\\ 2}{3}", "x"]
        );
        assert_eq!(
            split_block("\\begin{pmatrix} 1 \\\\ 2 \\end{pmatrix} \\\\ x"),
            vec!["\\begin{pmatrix} 1 \\\\ 2 \\end{pmatrix}", "x"]
        );
    }

    /// Una llave de conjunto escapada no es un grupo: si contara, el `\\` que
    /// sigue quedaría a profundidad 1 y el bloque no se partiría.
    #[test]
    fn an_escaped_brace_does_not_open_a_group() {
        assert_eq!(
            split_block("\\left\\{x = 2\\right\\} \\\\ y"),
            vec!["\\left\\{x = 2\\right\\}", "y"]
        );
    }

    #[test]
    fn a_stray_closing_brace_cannot_push_the_depth_below_zero() {
        assert_eq!(split_block("} \\\\ x"), vec!["}", "x"]);
    }
}
