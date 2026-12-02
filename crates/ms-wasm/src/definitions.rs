//! El entorno de un bloque: qué nombres se definieron y cómo se despliegan.
//!
//! **Desplegar una definición es definicional**: `f(x) := x^{2}` dice que `f(3)`
//! *es* `3^{2}`, no que se pueda reescribir a ello. Por eso el despliegue es un
//! paso de traza visible (invariante 2) pero no una regla del reescritor, y por
//! eso el verificador comprueba la expresión ya desplegada y nunca ve una
//! función del usuario.
//!
//! # Cuerpos cerrados
//!
//! Lo que se guarda de una definición es su cuerpo **ya desplegado** con todo lo
//! definido hasta ese momento. Así redefinir `f` más tarde no cambia lo que
//! significa una `g` escrita antes con ella, y desplegar una línea es una sola
//! pasada sin cascadas ni ciclos posibles. El precio: un símbolo libre en un
//! cuerpo (`f(x) := x + a`) no se define retroactivamente si `a` se define
//! después. El bloque es secuencial, y esa es la lectura que da.

use std::collections::BTreeMap;

use ms_assume::Assumptions;
use ms_core::{Arena, Builtin, CoreError, ExprId, Head, Node, SymId};
use ms_parse::FunctionNames;
use ms_rules::{DEFAULT_BUDGET, RULES, rewrite};
use ms_serialize::{EngineError, to_latex};

use crate::rule_error;

/// Id estable del paso de despliegue, para enlazar explicación y telemetría.
pub(crate) const UNFOLD_RULE_ID: &str = "definition-unfold";

const CORE_ERROR_KIND: &str = "core";
const CAPTURE_ERROR_KIND: &str = "definition-capture";
const DERIVATIVE_VARIABLE_ERROR_KIND: &str = "derivative-variable-defined";
const DEFINITION_ORDER_ERROR_KIND: &str = "definition-order";

#[derive(Clone, Debug)]
struct Definition {
    /// `Some` para `f(x) := …`, `None` para `a := …`.
    parameter: Option<SymId>,
    body: ExprId,
    /// El cuerpo tal y como se escribió, antes de desplegar. Es lo que muestra
    /// la tarjeta, y por eso redefinir un nombre que usa se rechaza.
    written: ExprId,
    /// Los argumentos que el cuerpo descartó al cerrarse y que todavía no se
    /// pueden comprobar porque dependen del parámetro o de un símbolo libre:
    /// `f(x) := g(\frac{1}{x})` con `g(t) := 3` debe fallar en `f(0)`. Se
    /// instancian y se comprueban en cada uso.
    conditions: Vec<ExprId>,
}

impl Definition {
    /// Todo lo que la definición contiene: cuerpo cerrado, cuerpo escrito y
    /// condiciones.
    fn parts(&self) -> impl Iterator<Item = ExprId> + '_ {
        [self.body, self.written]
            .into_iter()
            .chain(self.conditions.iter().copied())
    }

    /// ¿Contiene libre `symbol` lo que se insertaría al usarla? El cuerpo
    /// escrito no se inserta: solo lo cerrado y las condiciones.
    fn inserts_symbol(&self, arena: &Arena, symbol: SymId) -> bool {
        std::iter::once(self.body)
            .chain(self.conditions.iter().copied())
            .any(|part| contains_symbol(arena, part, symbol))
    }
}

/// Una definición ya reconocida en una línea `Define`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Declaration {
    pub(crate) name: SymId,
    pub(crate) parameter: Option<SymId>,
    pub(crate) target: ExprId,
    pub(crate) body: ExprId,
}

/// Un nombre desplegado: el árbol antes y después de sustituir su definición.
#[derive(Clone, Debug)]
pub(crate) struct Unfolding {
    pub(crate) name: String,
    pub(crate) before: ExprId,
    pub(crate) after: ExprId,
}

#[derive(Clone, Debug)]
pub(crate) struct Unfolded {
    pub(crate) expression: ExprId,
    pub(crate) steps: Vec<Unfolding>,
    /// Condiciones de dominio que siguen dependiendo de algún símbolo libre.
    /// Las demás ya se comprobaron al desplegar.
    pub(crate) conditions: Vec<ExprId>,
}

/// Lo definido hasta ahora. Una sola tabla: un nombre es o símbolo o función, y
/// redefinirlo sombrea lo anterior.
#[derive(Default)]
pub(crate) struct Environment {
    definitions: BTreeMap<SymId, Definition>,
}

impl Environment {
    /// Los nombres que el parser puede leer como `f(x)`. Se derivan de la tabla
    /// en vez de guardarse aparte: una lista paralela se desincroniza al
    /// sombrear.
    pub(crate) fn function_names(&self, arena: &Arena) -> FunctionNames {
        self.definitions
            .iter()
            .filter(|(_, definition)| definition.parameter.is_some())
            .filter_map(|(name, _)| arena.symbol_name(*name))
            .map(str::to_owned)
            .collect()
    }

    /// Rechaza definir `name` si una definición guardada lo usa, en su cuerpo
    /// escrito, en el cerrado o en sus condiciones: definirlo ahora no cambiaría esa definición (los cuerpos se
    /// guardan cerrados) y la lectura engañaría. El parámetro de una función no
    /// cuenta: está ligado.
    pub(crate) fn check_not_free_in_bodies(
        &self,
        arena: &Arena,
        name: SymId,
    ) -> Result<(), EngineError> {
        for (owner, definition) in &self.definitions {
            let mentions = definition.parts().any(|part| mentions_name(arena, part, name));
            if definition.parameter == Some(name) || !mentions {
                continue;
            }
            let (name, owner) = (
                arena.symbol_name(name).unwrap_or_default(),
                arena.symbol_name(*owner).unwrap_or_default(),
            );
            return Err(EngineError {
                kind: DEFINITION_ORDER_ERROR_KIND.to_owned(),
                message: format!(
                    "«{name}» ya se usó en la definición de «{owner}»: definirla ahora no \
                     cambiaría «{owner}». Define «{name}» antes que «{owner}»"
                ),
                span: None,
            });
        }
        Ok(())
    }

    pub(crate) fn define(&mut self, declaration: &Declaration, unfolded: &Unfolded) {
        self.definitions.insert(
            declaration.name,
            Definition {
                parameter: declaration.parameter,
                body: unfolded.expression,
                written: declaration.body,
                conditions: unfolded.conditions.clone(),
            },
        );
    }

    /// Despliega, un paso por nombre y en orden de aparición, todo nombre
    /// definido que `expression` use.
    ///
    /// Cada pasada sustituye un solo nombre y **no vuelve a escanear lo que
    /// inserta**: los cuerpos guardados no contienen ningún nombre definido
    /// —`define_line` los cierra al guardarlos y rechaza definir después un
    /// nombre que uno de ellos deja libre—, así que el resultado es el de una
    /// sustitución simultánea y no depende del orden.
    ///
    /// `protected` es el parámetro de la definición que se está leyendo: dentro
    /// de `f(x) := …` la `x` es el parámetro aunque `x := 3` exista antes.
    pub(crate) fn unfold(
        &self,
        arena: &mut Arena,
        expression: ExprId,
        protected: Option<SymId>,
    ) -> Result<Unfolded, EngineError> {
        let mut pending = Vec::new();
        let (expression, steps) = self.unfold_tree(arena, expression, protected, &mut pending)?;

        // **Un argumento descartado no desaparece sin rastro**: `g(t) := 5` con
        // `g(\frac{1}{a})` y `a := 0` es una división entre cero. Se comprueba
        // aquí, con todo ya desplegado, porque al descartarlo `a` todavía era
        // simbólica. Comprobar una condición puede descartar otras más
        // pequeñas, de ahí la cola.
        let mut conditions = Vec::new();
        while let Some(condition) = pending.pop() {
            let (condition, _) = self.unfold_tree(arena, condition, protected, &mut pending)?;
            rewrite(arena, condition, RULES, &Assumptions::new(), DEFAULT_BUDGET)
                .map_err(|error| rule_error(&error))?;
            // Con símbolos libres no se sabe todavía: viaja con la definición.
            if has_symbol(arena, condition) && !conditions.contains(&condition) {
                conditions.push(condition);
            }
        }

        Ok(Unfolded {
            expression,
            steps,
            conditions,
        })
    }

    /// Despliega el árbol, un paso por nombre, y apunta en `conditions` lo que
    /// descartó.
    fn unfold_tree(
        &self,
        arena: &mut Arena,
        expression: ExprId,
        protected: Option<SymId>,
        conditions: &mut Vec<ExprId>,
    ) -> Result<(ExprId, Vec<Unfolding>), EngineError> {
        let mut used = Vec::new();
        self.collect_used(arena, expression, protected, &mut used);

        // Sin nada que desplegar también se comprueba la derivada: derivar
        // respecto de un nombre definido no tiene sentido con o sin pasos.
        self.expand(arena, expression, protected, None, &mut Vec::new())?;

        let mut current = expression;
        let mut steps = Vec::with_capacity(used.len());
        for name in used {
            let next = self.expand(arena, current, protected, Some(name), conditions)?;
            if next == current {
                continue;
            }
            let display = arena.symbol_name(name).unwrap_or_default().to_owned();
            steps.push(Unfolding {
                name: display,
                before: current,
                after: next,
            });
            current = next;
        }
        Ok((current, steps))
    }

    /// Una pasada sobre el árbol. `only` limita qué nombre se sustituye;
    /// `None` no sustituye nada y solo valida (la derivada).
    fn expand(
        &self,
        arena: &mut Arena,
        id: ExprId,
        protected: Option<SymId>,
        only: Option<SymId>,
        conditions: &mut Vec<ExprId>,
    ) -> Result<ExprId, EngineError> {
        match arena.get(id) {
            Some(Node::Sym(symbol)) => {
                let symbol = *symbol;
                let wanted = only == Some(symbol) && Some(symbol) != protected;
                let Some(definition) = self.definitions.get(&symbol).filter(|d| wanted && d.parameter.is_none()) else {
                    return Ok(id);
                };
                // Un símbolo cuyo cuerpo menciona el parámetro de la definición
                // que se lee lo capturaría: `a := x+1` y luego `f(x) := ax` no
                // son `f(x) = (x+1)x` a menos que se diga. Se rechaza.
                if protected.is_some_and(|p| definition.inserts_symbol(arena, p)) {
                    return Err(capture_error(arena, symbol, protected));
                }
                return Ok(definition.body);
            }
            Some(Node::App { head: Head::UserFn(function), .. }) => {
                let function = *function;
                if only == Some(function)
                    && let Some(definition) = self.definitions.get(&function)
                    && definition.parameter.is_some()
                {
                    return self.apply(arena, id, definition, protected, only, conditions);
                }
            }
            Some(Node::App { head: Head::Fn(Builtin::Derivative), .. }) => {
                return self.expand_derivative(arena, id, protected, only, conditions);
            }
            Some(Node::Int(_) | Node::Rat(_) | Node::App { .. }) | None => {}
        }
        map_children(arena, id, &mut |arena, child| {
            self.expand(arena, child, protected, only, conditions)
        })
    }

    /// `f(arg)`: el argumento se despliega **antes** y entra al cuerpo.
    fn apply(
        &self,
        arena: &mut Arena,
        call: ExprId,
        definition: &Definition,
        protected: Option<SymId>,
        only: Option<SymId>,
        conditions: &mut Vec<ExprId>,
    ) -> Result<ExprId, EngineError> {
        let Some(parameter) = definition.parameter else {
            return Ok(call);
        };
        let arguments = arena.app_args(call).map(<[ExprId]>::to_vec).unwrap_or_default();
        let [argument] = arguments.as_slice() else {
            return Ok(call);
        };
        let argument = self.expand(arena, *argument, protected, only, conditions)?;

        // El cuerpo se inserta con sus símbolos libres: si uno es el parámetro
        // de la definición que se está construyendo, la capturaría.
        if let Some(own) = protected
            && own != parameter
            && definition.inserts_symbol(arena, own)
        {
            let name = arena.symbol_name(own).unwrap_or_default().to_owned();
            return Err(capture_error_named(&name));
        }

        // Nunca se descarta un argumento sin comprobarlo: `f(\frac{1}{0})` con
        // `f(x) := 3` no vale 3. Se apunta como condición y `unfold` la
        // comprueba cuando todo está desplegado.
        if !contains_symbol(arena, definition.body, parameter) {
            conditions.push(argument);
        }
        for condition in &definition.conditions {
            conditions.push(replace_symbol(arena, *condition, parameter, argument)?);
        }
        replace_symbol(arena, definition.body, parameter, argument)
    }

    /// `\frac{d}{dx}`: la variable es la de derivar, no un valor. Si `x` está
    /// definida como 2, `\frac{d}{d2}` no significa nada.
    fn expand_derivative(
        &self,
        arena: &mut Arena,
        id: ExprId,
        protected: Option<SymId>,
        only: Option<SymId>,
        conditions: &mut Vec<ExprId>,
    ) -> Result<ExprId, EngineError> {
        let args = arena.app_args(id).map(<[ExprId]>::to_vec).unwrap_or_default();
        let [operand, variable] = args.as_slice() else {
            return Ok(id);
        };
        if let Some(Node::Sym(symbol)) = arena.get(*variable) {
            let symbol = *symbol;
            if Some(symbol) != protected
                && let Some(definition) = self.definitions.get(&symbol)
                && definition.parameter.is_none()
            {
                return Err(derivative_error(arena, symbol, definition.body));
            }
        }
        let operand = self.expand(arena, *operand, protected, only, conditions)?;
        arena
            .app(Head::Fn(Builtin::Derivative), &[operand, *variable])
            .map_err(core_error)
    }

    /// Los nombres definidos que aparecen, cada uno una vez y en el orden en que
    /// se leen.
    fn collect_used(
        &self,
        arena: &Arena,
        id: ExprId,
        protected: Option<SymId>,
        used: &mut Vec<SymId>,
    ) {
        let name = match arena.get(id) {
            Some(Node::Sym(symbol)) if Some(*symbol) != protected => {
                self.is_symbol_definition(*symbol).then_some(*symbol)
            }
            Some(Node::App {
                head: Head::UserFn(function),
                ..
            }) => self.is_function_definition(*function).then_some(*function),
            Some(Node::Sym(_) | Node::Int(_) | Node::Rat(_) | Node::App { .. }) | None => None,
        };
        if let Some(name) = name
            && !used.contains(&name)
        {
            used.push(name);
        }

        for child in arena.app_args(id).unwrap_or_default() {
            self.collect_used(arena, *child, protected, used);
        }
    }

    fn is_symbol_definition(&self, name: SymId) -> bool {
        self.definitions
            .get(&name)
            .is_some_and(|definition| definition.parameter.is_none())
    }

    fn is_function_definition(&self, name: SymId) -> bool {
        self.definitions
            .get(&name)
            .is_some_and(|definition| definition.parameter.is_some())
    }
}

/// La definición que una línea `Define` declara, si tiene la forma que el
/// parser produce.
pub(crate) fn declaration_of(arena: &Arena, define: ExprId) -> Option<Declaration> {
    let [target, body] = arena.app_args(define)? else {
        return None;
    };
    let (target, body) = (*target, *body);

    if let Some(Node::Sym(name)) = arena.get(target) {
        return Some(Declaration {
            name: *name,
            parameter: None,
            target,
            body,
        });
    }

    let Some(Head::UserFn(name)) = arena.head_of(target) else {
        return None;
    };
    let [parameter] = arena.app_args(target)? else {
        return None;
    };
    let Some(Node::Sym(parameter)) = arena.get(*parameter) else {
        return None;
    };
    Some(Declaration {
        name,
        parameter: Some(*parameter),
        target,
        body,
    })
}

/// Una función del usuario que **sigue** en el árbol: no tiene definición, y el
/// motor no sabe qué calcula.
pub(crate) fn undefined_function(arena: &Arena, id: ExprId) -> Option<SymId> {
    if let Some(Head::UserFn(name)) = arena.head_of(id) {
        return Some(name);
    }
    arena
        .app_args(id)
        .unwrap_or_default()
        .iter()
        .find_map(|child| undefined_function(arena, *child))
}

/// ¿Aparece `name` en `id`, como símbolo o como función aplicada?
fn mentions_name(arena: &Arena, id: ExprId, name: SymId) -> bool {
    if arena.head_of(id) == Some(Head::UserFn(name)) || arena.get(id) == Some(&Node::Sym(name)) {
        return true;
    }
    arena
        .app_args(id)
        .unwrap_or_default()
        .iter()
        .any(|child| mentions_name(arena, *child, name))
}

fn has_symbol(arena: &Arena, id: ExprId) -> bool {
    if matches!(arena.get(id), Some(Node::Sym(_))) {
        return true;
    }
    arena
        .app_args(id)
        .unwrap_or_default()
        .iter()
        .any(|child| has_symbol(arena, *child))
}

fn contains_symbol(arena: &Arena, id: ExprId, symbol: SymId) -> bool {
    if arena.get(id) == Some(&Node::Sym(symbol)) {
        return true;
    }
    arena
        .app_args(id)
        .unwrap_or_default()
        .iter()
        .any(|child| contains_symbol(arena, *child, symbol))
}

fn replace_symbol(
    arena: &mut Arena,
    id: ExprId,
    target: SymId,
    replacement: ExprId,
) -> Result<ExprId, EngineError> {
    if arena.get(id) == Some(&Node::Sym(target)) {
        return Ok(replacement);
    }
    map_children(arena, id, &mut |arena, child| {
        replace_symbol(arena, child, target, replacement)
    })
}

/// Reconstruye `id` con cada hijo transformado. Sin cambios devuelve el mismo
/// id, así que «no cambió nada» se comprueba comparando dos enteros.
///
/// `app` no canonicaliza ni ordena: el orden que escribió el usuario se
/// conserva hasta que el reescritor canonicaliza.
fn map_children(
    arena: &mut Arena,
    id: ExprId,
    transform: &mut dyn FnMut(&mut Arena, ExprId) -> Result<ExprId, EngineError>,
) -> Result<ExprId, EngineError> {
    let Some(Node::App { head, .. }) = arena.get(id) else {
        return Ok(id);
    };
    let head = *head;
    let children = arena
        .app_args(id)
        .map(<[ExprId]>::to_vec)
        .ok_or_else(|| core_error(CoreError::UnknownExpr(id)))?;

    let mut transformed = Vec::with_capacity(children.len());
    for child in &children {
        transformed.push(transform(arena, *child)?);
    }
    if transformed == children {
        return Ok(id);
    }
    arena.app(head, &transformed).map_err(core_error)
}

fn core_error(error: CoreError) -> EngineError {
    EngineError {
        kind: CORE_ERROR_KIND.to_owned(),
        message: error.to_string(),
        span: None,
    }
}

fn capture_error(arena: &Arena, name: SymId, parameter: Option<SymId>) -> EngineError {
    let name = arena.symbol_name(name).unwrap_or_default();
    let parameter = parameter
        .and_then(|parameter| arena.symbol_name(parameter))
        .unwrap_or_default();
    EngineError {
        kind: CAPTURE_ERROR_KIND.to_owned(),
        message: format!(
            "«{name}» se define con «{parameter}», que aquí es el parámetro: \
             usa otro nombre para el parámetro"
        ),
        span: None,
    }
}

fn capture_error_named(parameter: &str) -> EngineError {
    EngineError {
        kind: CAPTURE_ERROR_KIND.to_owned(),
        message: format!(
            "«{parameter}» es el parámetro de esta definición y también aparece libre \
             en la función que usa: usa otro nombre para el parámetro"
        ),
        span: None,
    }
}

fn derivative_error(arena: &Arena, name: SymId, body: ExprId) -> EngineError {
    let name = arena.symbol_name(name).unwrap_or_default();
    let value = to_latex(arena, body).unwrap_or_default();
    EngineError {
        kind: DERIVATIVE_VARIABLE_ERROR_KIND.to_owned(),
        message: format!(
            "«{name}» está definida como {value}; no se puede derivar respecto de una constante"
        ),
        span: None,
    }
}
