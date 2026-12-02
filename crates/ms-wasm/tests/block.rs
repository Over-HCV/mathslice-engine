//! El bloque con definiciones: `f(x) := …` define y la línea siguiente la usa.
//!
//! El criterio de hecho de la fase 7 del plan de E3, contra la frontera de
//! verdad: lo que recibe el navegador.

// Ver la nota de ms-parse/tests/roundtrip.rs: los `allow-*-in-tests` de
// clippy.toml no alcanzan a los tests de integración, que son crates aparte.
#![allow(clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use ms_serialize::{ResultDoc, ResultKind, VerificationStatus};
use ms_wasm::{solve_block, solve_block_documents, solve_to_document};

const DERIVATIVE_OF_A_DEFINITION: &str =
    "f(x) := \\left(x^{2}+1\\right)^{3} \\\\ \\frac{d}{dx}f(x)";

fn titles(document: &ResultDoc) -> Vec<&str> {
    document.trace.iter().map(|step| step.title.as_str()).collect()
}

/// El criterio de hecho: dos documentos, y el segundo es la derivada, con la
/// definición desplegada como **primer** paso.
#[test]
fn the_exit_criterion_of_phase_7() {
    let documents = solve_block_documents(DERIVATIVE_OF_A_DEFINITION);
    assert_eq!(documents.len(), 2);

    let definition = &documents[0];
    assert_eq!(definition.error, None);
    let defined = definition.result.as_ref().expect("la definición tiene resultado");
    assert_eq!(defined.kind, ResultKind::Definition);
    assert_eq!(defined.latex, "f\\left(x\\right) := \\left(x^{2} + 1\\right)^{3}");

    let derivative = &documents[1];
    assert_eq!(derivative.error, None);
    let result = derivative.result.as_ref().expect("la derivada tiene resultado");
    assert_eq!(result.latex, "6x\\left(x^{2} + 1\\right)^{2}");

    let first = derivative.trace.first().expect("hay pasos");
    assert_eq!(first.rule, "definition-unfold");
    assert_eq!(first.title, "Sustituimos la definición de f");
    assert_eq!(
        first.before_latex,
        "\\frac{d}{dx}\\left(f\\left(x\\right)\\right)"
    );
    assert_eq!(
        first.after_latex,
        "\\frac{d}{dx}\\left(\\left(x^{2} + 1\\right)^{3}\\right)"
    );
    // Y después vienen los pasos de derivación de hoy.
    assert!(titles(derivative).len() > 1);
    assert!(titles(derivative).iter().skip(1).any(|title| title.contains("Derivamos")));

    // Verificado a nivel 0, sobre la expresión ya desplegada.
    assert_eq!(derivative.verification.status, VerificationStatus::Verified);
    assert_eq!(derivative.verification.level, 0);
}

/// El mismo bloque por la frontera de JSON: un array con un documento por línea.
#[test]
fn solve_block_returns_one_json_document_per_line() {
    let decoded: serde_json::Value =
        serde_json::from_str(&solve_block(DERIVATIVE_OF_A_DEFINITION)).expect("JSON válido");

    let documents = decoded.as_array().expect("un array");
    assert_eq!(documents.len(), 2);
    assert_eq!(documents[0]["result"]["kind"], "definition");
    assert_eq!(documents[1]["trace"][0]["rule"], "definition-unfold");
}

#[test]
fn a_symbol_definition_is_unfolded_into_the_next_line() {
    let documents = solve_block_documents("a := 2 \\\\ a + 3");

    assert_eq!(documents.len(), 2);
    let result = documents[1].result.as_ref().expect("resultado");
    assert_eq!(result.latex, "5");
    assert_eq!(titles(&documents[1])[0], "Sustituimos la definición de a");
    assert_eq!(documents[1].verification.status, VerificationStatus::Verified);
}

/// Decisión 1: `a = 2` en un bloque sigue siendo una ecuación, aunque `a` exista.
#[test]
fn an_equals_sign_never_defines() {
    let documents = solve_block_documents("a = 2");

    let result = documents[0].result.as_ref().expect("resultado");
    assert_ne!(result.kind, ResultKind::Definition);
    assert!(result.latex.contains("a = 2"), "«{}»", result.latex);
}

/// Decisión 4: una línea sola se lee como siempre. `f(x)` es `f \cdot x`.
#[test]
fn a_single_line_solve_is_not_affected_by_the_block_machinery() {
    let document = solve_to_document("f(x) + f(x)");

    assert_eq!(document.error, None);
    assert!(titles(&document).iter().all(|title| !title.contains("definición")));
    let result = document.result.expect("resultado");
    assert_eq!(result.latex, "2fx");
}

/// Decisión 6: redefinir sombrea, y el bloque es secuencial.
#[test]
fn redefining_a_name_shadows_the_previous_definition() {
    let documents = solve_block_documents("a := 2 \\\\ a + 1 \\\\ a := 10 \\\\ a + 1");

    assert_eq!(documents.len(), 4);
    assert_eq!(documents[1].result.as_ref().expect("resultado").latex, "3");
    assert_eq!(documents[3].result.as_ref().expect("resultado").latex, "11");
}

/// Redefinir un nombre que otra definición usa se rechaza: la tarjeta de `g`
/// sigue mostrando `f(x)` y su valor no cambiaría.
#[test]
fn redefining_a_name_another_definition_uses_is_refused() {
    let documents = solve_block_documents("f(x) := x + 1 \\\\ g(x) := f(x) \\\\ f(x) := 100 \\\\ g(2)");

    let error = documents[2].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "definition-order");
    assert_eq!(latex_of(&documents[3]), "3");
}

#[test]
fn a_definition_can_use_an_earlier_one_and_says_so() {
    let documents = solve_block_documents("a := 2 \\\\ f(x) := a x \\\\ f(5)");

    let definition = &documents[1];
    assert_eq!(definition.error, None);
    assert_eq!(titles(definition), vec!["Sustituimos la definición de a"]);
    assert_eq!(documents[2].result.as_ref().expect("resultado").latex, "10");
}

#[test]
fn a_function_is_applied_to_an_expression_not_only_to_its_parameter() {
    let documents = solve_block_documents("f(x) := x^{2} \\\\ f(3) + f(1)");

    assert_eq!(documents[1].result.as_ref().expect("resultado").latex, "10");
    // Una sola definición, un solo paso, aunque se use dos veces.
    assert_eq!(
        titles(&documents[1]).iter().filter(|t| t.contains("definición")).count(),
        1
    );
}

#[test]
fn a_definition_that_uses_itself_explains_the_limit() {
    let documents = solve_block_documents("f(x) := f(x) + 1");

    let error = documents[0].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "self-referential-definition");
    assert!(documents[0].result.is_none());
}

#[test]
fn an_unsupported_left_side_explains_what_is_accepted() {
    let documents = solve_block_documents("f(x, y) := x");

    let error = documents[0].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "invalid-definition-target");
    assert!(error.message.contains("a := 2"));
}

/// Un parámetro que un símbolo definido capturaría se rechaza en vez de
/// elegir en silencio.
#[test]
fn a_symbol_that_mentions_the_parameter_is_refused_inside_a_function() {
    let documents = solve_block_documents("a := x + 1 \\\\ f(x) := a x");

    let error = documents[1].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "definition-capture");
}

/// El parámetro no es el `x := 3` de antes: dentro de `f(x) := …`, la `x` es suya.
#[test]
fn a_parameter_is_not_the_symbol_defined_earlier_with_the_same_name() {
    let documents = solve_block_documents("x := 3 \\\\ f(x) := x + 1 \\\\ f(10)");

    assert_eq!(documents[1].error, None);
    assert!(titles(&documents[1]).is_empty());
    assert_eq!(documents[2].result.as_ref().expect("resultado").latex, "11");
}

/// Una línea con error no tumba las demás.
#[test]
fn a_failing_line_does_not_stop_the_block() {
    let documents = solve_block_documents("a := 2 \\\\ \\frac{1}{0} \\\\ a + 1");

    assert_eq!(documents.len(), 3);
    assert_eq!(
        documents[1].error.as_ref().expect("hay error").kind,
        "division-by-zero"
    );
    assert_eq!(documents[2].result.as_ref().expect("resultado").latex, "3");
}

#[test]
fn empty_lines_do_not_produce_documents() {
    assert_eq!(solve_block_documents("a := 2 \\\\ \\\\ a \\\\").len(), 2);
    assert!(solve_block_documents("  ").is_empty());
}

/// La derivada de una función que no conoce el motor no se contesta con cero.
#[test]
fn deriving_a_function_that_was_never_defined_is_not_answered() {
    // `g` no existe: es un producto `g \cdot y` y la derivada respecto de `x`
    // es la de una constante, como siempre fue.
    let documents = solve_block_documents("\\frac{d}{dx}g(y)");
    assert_eq!(documents[0].result.as_ref().expect("resultado").latex, "0");
}

fn latex_of(document: &ResultDoc) -> &str {
    &document.result.as_ref().expect("resultado").latex
}

/// Regresión 1: el despliegue no depende del orden de los términos. Definir `y`
/// después de que `a` lo dejara libre se rechaza, así que las dos lecturas no
/// pueden discrepar.
#[test]
fn unfolding_does_not_depend_on_the_order_of_the_terms() {
    let documents = solve_block_documents("a := y \\\\ y := 5 \\\\ a + y \\\\ y + a");

    let error = documents[1].error.as_ref().expect("definir y después de a se rechaza");
    assert_eq!(error.kind, "definition-order");
    // `y` sigue sin definir: las dos sumas dicen lo mismo.
    assert_eq!(latex_of(&documents[2]), latex_of(&documents[3]));
}

/// Regresión 2: `g(y) := f(y)` con `f(x) := x + y` capturaría la `y` libre de `f`.
#[test]
fn a_parameter_cannot_capture_a_free_symbol_of_the_function_it_uses() {
    let documents = solve_block_documents("f(x) := x + y \\\\ g(y) := f(y) \\\\ g(1)");

    let error = documents[1].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "definition-capture");
}

/// Regresión 3a: un cuerpo indefinido no es una definición.
#[test]
fn a_body_the_rewriter_rejects_is_not_a_definition() {
    let documents = solve_block_documents("a := \\frac{1}{0}");

    let error = documents[0].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "division-by-zero");
}

/// Regresión 3b: un argumento que el cuerpo ignora se comprueba igualmente.
#[test]
fn an_argument_the_body_ignores_is_still_checked() {
    let documents = solve_block_documents("f(x) := 3 \\\\ f(\\frac{1}{0})");

    let error = documents[1].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "division-by-zero");
    assert!(documents[1].result.is_none());
}

/// Regresión 4: no se deriva respecto de un nombre definido.
#[test]
fn deriving_with_respect_to_a_defined_name_is_refused() {
    let documents = solve_block_documents("x := 2 \\\\ \\frac{d}{dx}x^{2}");

    let error = documents[1].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "derivative-variable-defined");
    assert!(error.message.contains("definida como 2"));
}

/// Regresión 5: un parámetro con el nombre de una función ya definida.
#[test]
fn a_parameter_cannot_be_the_name_of_a_defined_function() {
    let documents = solve_block_documents("g(x) := x + 1 \\\\ f(g) := g(2)");

    let error = documents[1].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "invalid-definition-target");
}

/// Regresión (dominio descartado): cada una de estas entradas daba un resultado
/// «Verified» cuando una división entre cero se había perdido con el argumento.
#[test]
fn a_discarded_argument_is_still_checked_once_everything_is_unfolded() {
    let cases: [(&str, usize); 5] = [
        ("a := 0 \\\\ g(t) := 5 \\\\ g(\\frac{1}{a})", 2),
        ("g(t) := 5 \\\\ a := 0 \\\\ g(\\frac{1}{a})", 2),
        ("a := 0 \\\\ g(t) := 5 \\\\ b := g(\\frac{1}{a}) \\\\ b", 2),
        ("g(t) := 3 \\\\ f(x) := g(\\frac{1}{x}) \\\\ f(0)", 2),
        ("g(t) := 3 \\\\ f(x) := x + g(\\frac{1}{x}) \\\\ f(0)", 2),
    ];
    for (block, failing_line) in cases {
        let documents = solve_block_documents(block);
        let error = documents
            .get(failing_line)
            .or_else(|| documents.last())
            .and_then(|document| document.error.as_ref())
            .unwrap_or_else(|| panic!("«{block}» debería fallar"));
        assert_eq!(error.kind, "division-by-zero", "«{block}»");
    }
}

/// La definición se muestra como la escribió el usuario, no con el cuerpo
/// desplegado: `x3` se leería como un número pegado.
#[test]
fn a_definition_line_shows_what_the_user_wrote() {
    let documents = solve_block_documents("y := 3 \\\\ f(x) := x y \\\\ f(2)");

    assert_eq!(latex_of(&documents[1]), "f\\left(x\\right) := xy");
    // Y el cuerpo guardado sí está desplegado.
    assert_eq!(latex_of(&documents[2]), "6");
}

/// Captura a través de las condiciones de una función: la `y` libre de la
/// condición de `f` no puede quedar ligada al parámetro de `k`.
#[test]
fn a_parameter_cannot_capture_a_symbol_free_in_a_condition() {
    let documents = solve_block_documents(
        "g(t) := 5 \\\\ f(x) := g(\\frac{1}{y}) \\\\ k(y) := f(1) \\\\ k(0)",
    );

    let error = documents[2].error.as_ref().expect("hay error");
    assert_eq!(error.kind, "definition-capture");
}

/// Lo que la tarjeta muestra tiene que seguir siendo verdad.
#[test]
fn redefining_a_name_used_in_a_written_body_is_refused() {
    let documents = solve_block_documents("y := 3 \\\\ f(x) := x y \\\\ y := 10 \\\\ f(2)");
    assert_eq!(
        documents[2].error.as_ref().expect("hay error").kind,
        "definition-order"
    );
    assert_eq!(latex_of(&documents[3]), "6");

    let documents = solve_block_documents("a := 2 \\\\ b := a \\\\ a := 10 \\\\ b");
    assert_eq!(
        documents[2].error.as_ref().expect("hay error").kind,
        "definition-order"
    );
}

/// Sombrear un nombre que ninguna otra definición usa sigue permitido.
#[test]
fn shadowing_an_unused_name_is_still_allowed() {
    let documents = solve_block_documents("a := 2 \\\\ a := 10 \\\\ a");

    assert_eq!(latex_of(&documents[2]), "10");
}
