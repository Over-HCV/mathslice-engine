//! `:=` y las funciones definidas: qué se lee como definición, cuándo `f(x)` es
//! una llamada, y qué se rechaza con su explicación.

// Ver la nota de relations.rs: los `allow-*-in-tests` de clippy.toml no alcanzan a
// los tests de integración, que son crates aparte.
#![allow(clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use ms_core::{Arena, Head};
use ms_parse::{FunctionNames, parse, parse_with_functions};
use ms_serialize::to_latex;

fn known(names: &[&str]) -> FunctionNames {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn rejection_kind(latex: &str, functions: &FunctionNames) -> &'static str {
    let mut arena = Arena::new();
    parse_with_functions(&mut arena, latex, functions)
        .err()
        .unwrap_or_else(|| panic!("«{latex}» se aceptó, y no debería"))
        .kind_id()
}

#[test]
fn a_symbol_definition_parses_to_define() {
    let mut arena = Arena::new();
    let parsed = parse(&mut arena, "a := 2").expect("parse");

    assert_eq!(arena.head_of(parsed), Some(Head::Define));
    assert_eq!(to_latex(&arena, parsed).expect("to_latex"), "a := 2");
}

#[test]
fn coloneqq_is_the_same_definition_as_the_ascii_sign() {
    let mut arena = Arena::new();
    let written = parse(&mut arena, "a \\coloneqq 2").expect("parse");
    let typed = parse(&mut arena, "a := 2").expect("parse");

    assert_eq!(written, typed);
}

/// El criterio de la decisión 1: `a = 2` sigue siendo una ecuación.
#[test]
fn a_plain_equals_is_still_an_equation() {
    let mut arena = Arena::new();
    let parsed = parse(&mut arena, "a = 2").expect("parse");

    assert_eq!(arena.head_of(parsed), Some(Head::Equal));
}

#[test]
fn a_function_definition_has_a_user_function_on_the_left() {
    let mut arena = Arena::new();
    let parsed = parse(&mut arena, "f(x) := \\left(x^{2}+1\\right)^{3}").expect("parse");

    assert_eq!(arena.head_of(parsed), Some(Head::Define));
    let target = arena.app_args(parsed).expect("args")[0];
    assert!(matches!(arena.head_of(target), Some(Head::UserFn(_))));
}

/// La decisión 4: sin el conjunto de nombres, `f(x)` es `f \cdot x`, y una línea
/// suelta se lee exactamente como antes.
#[test]
fn without_a_known_function_f_of_x_is_a_product() {
    let mut arena = Arena::new();
    let parsed = parse(&mut arena, "f(x)").expect("parse");

    assert_eq!(arena.head_of(parsed), Some(Head::Times));
}

#[test]
fn with_a_known_function_f_of_x_is_a_call() {
    let mut arena = Arena::new();
    let parsed = parse_with_functions(&mut arena, "2f(x)^{2}", &known(&["f"])).expect("parse");

    assert_eq!(arena.head_of(parsed), Some(Head::Times));
    assert_eq!(
        to_latex(&arena, parsed).expect("to_latex"),
        "2f\\left(x\\right)^{2}"
    );
}

#[test]
fn a_known_name_without_parentheses_stays_a_symbol() {
    let mut arena = Arena::new();
    let parsed = parse_with_functions(&mut arena, "f x", &known(&["f"])).expect("parse");

    assert_eq!(to_latex(&arena, parsed).expect("to_latex"), "fx");
}

#[test]
fn a_definition_round_trips_through_the_writer() {
    let functions = known(&["g"]);
    for source in ["a := 2", "f(x) := x^{2} + 1", "f(x) := g\\left(x\\right) + 3"] {
        let mut arena = Arena::new();
        let parsed = parse_with_functions(&mut arena, source, &functions).expect("parse");
        let canonical = arena.canonicalize(parsed).expect("canonicalize").id();
        let written = to_latex(&arena, canonical).expect("to_latex");

        let reparsed = parse_with_functions(&mut arena, &written, &functions).expect("reparse");
        let again = arena.canonicalize(reparsed).expect("canonicalize").id();
        assert_eq!(again, canonical, "«{source}» no cierra el round-trip: «{written}»");
    }
}

#[test]
fn only_a_name_or_a_one_parameter_function_can_be_defined() {
    let none = FunctionNames::new();
    for source in [
        "2 := 3",
        "x + 1 := 3",
        "f(x, y) := x",
        "f(2) := x",
        "f(f) := 1",
        "(a := 2)",
        "1 + (a := 2)",
    ] {
        assert_eq!(
            rejection_kind(source, &none),
            "invalid-definition-target",
            "«{source}»"
        );
    }
}

#[test]
fn a_definition_cannot_use_itself() {
    let none = FunctionNames::new();

    assert_eq!(
        rejection_kind("f(x) := f(x) + 1", &none),
        "self-referential-definition"
    );
    assert_eq!(rejection_kind("a := a + 1", &none), "self-referential-definition");
    // Sombrear sin nombrarse a sí misma sí se puede; usar la anterior no: el
    // cuerpo de la nueva no puede significar a la vez lo viejo y lo nuevo.
    assert_eq!(
        rejection_kind("f(x) := f(x) + 1", &known(&["f"])),
        "self-referential-definition"
    );
}

#[test]
fn a_known_function_takes_exactly_one_argument() {
    assert_eq!(
        rejection_kind("f(1, 2)", &known(&["f"])),
        "user-function-arity"
    );
}

#[test]
fn a_definition_has_a_body_and_only_one_sign() {
    let none = FunctionNames::new();

    assert_eq!(rejection_kind("a :=", &none), "unexpected-end");
    assert_eq!(rejection_kind("a := b := 1", &none), "unexpected-token");
    assert_eq!(rejection_kind("a := b = 1", &none), "unexpected-token");
    // Un `:` suelto no es nada.
    assert_eq!(rejection_kind("a : 1", &none), "unexpected-token");
}
