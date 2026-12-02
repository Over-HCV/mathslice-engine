//! Expr → JSON estructural.
//!
//! Es el **formato primario del wire** (02-architecture.md §1): el árbol, no la
//! cadena LaTeX. LaTeX viaja en paralelo para consumo directo, pero un
//! consumidor que quiera razonar sobre la expresión —una escena de vídeo, una
//! tabla, un diagrama— lee esto.
//!
//! Los enteros van como **cadenas**, no como números JSON: son bignum y
//! `JSON.parse` los destrozaría en silencio al pasar de 2^53.

use ms_core::{Arena, ExprId, Head, Node};
use serde_json::{Value, json};

use crate::error::SerializeError;

pub fn to_json(arena: &Arena, id: ExprId) -> Result<Value, SerializeError> {
    let node = arena.get(id).ok_or(SerializeError::UnknownExpr(id))?;

    match node {
        Node::Int(value) => Ok(json!({ "int": value.to_string() })),
        Node::Rat(value) => Ok(json!({
            "rat": [value.numer().to_string(), value.denom().to_string()]
        })),
        Node::Sym(sym) => {
            let name = arena
                .symbol_name(*sym)
                .ok_or(SerializeError::UnknownSymbol(*sym))?;
            Ok(json!({ "sym": name }))
        }
        Node::App { head, args } => {
            let args = arena
                .args_of(*args)
                .ok_or(SerializeError::UnknownExpr(id))?
                .to_vec();
            let mut encoded = Vec::with_capacity(args.len());
            for arg in args {
                encoded.push(to_json(arena, arg)?);
            }
            // El nombre de la función viaja en su **propio** campo y no dentro
            // de `h`: así `h` sigue siendo un conjunto cerrado sobre el que
            // TypeScript puede discriminar, en vez de una cadena libre.
            let mut object = serde_json::Map::new();
            object.insert("h".to_owned(), json!(head_name(*head)));
            if let Some(name) = function_name(arena, *head)? {
                object.insert("fn".to_owned(), json!(name));
            }
            object.insert("a".to_owned(), json!(encoded));
            Ok(Value::Object(object))
        }
    }
}

fn head_name(head: Head) -> &'static str {
    match head {
        Head::Plus => "Plus",
        Head::Times => "Times",
        Head::Power => "Power",
        Head::Fn(_) => "Fn",
        Head::UserFn(_) => "UserFn",
        Head::Define => "Define",
        Head::Equal => "Equal",
        Head::Solutions => "Solutions",
    }
}

/// El nombre de la función en el campo `fn`. Una del usuario lo lleva en la tabla
/// de símbolos de la arena, no en el enum, y por eso necesita preguntarla.
fn function_name(arena: &Arena, head: Head) -> Result<Option<String>, SerializeError> {
    match head {
        Head::Fn(builtin) => Ok(Some(builtin.name().to_owned())),
        Head::UserFn(symbol) => arena
            .symbol_name(symbol)
            .map(|name| Some(name.to_owned()))
            .ok_or(SerializeError::UnknownSymbol(symbol)),
        Head::Plus | Head::Times | Head::Power | Head::Define | Head::Equal | Head::Solutions => {
            Ok(None)
        }
    }
}
