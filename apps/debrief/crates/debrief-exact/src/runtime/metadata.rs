//! Names of methods, types and fields, put together from .NET's tables by the pure [`names`](crate::names).
//!
//! **Never hold a lock while one of these functions runs.** .NET may stop the thread inside them until a collection has ended, and the collection
//! asks for the same lock.

use super::com::{Info, Tables};
use crate::limits;
use crate::{names, signature};

/// What is known of a method.
#[derive(Debug, Clone)]
pub struct MethodName {
    /// The type, with the types around it.
    pub of: String,
    /// The whole name.
    pub name: String,
    /// The modules that its code rests on: its own and those of its type arguments. When one of them goes, so does the code.
    pub modules: Vec<usize>,
}

/// A type by its number in a module's tables, with the types around it.
fn type_name(tables: &Tables, token: u32) -> Option<String> {
    let mut parts = vec![tables.type_name(token)?];
    let mut at = token;
    while let Some(outer) = tables.outer_type(at).filter(|_| parts.len() < limits::OUTER_TYPES) {
        parts.push(tables.type_name(outer)?);
        at = outer;
    }
    Some(names::nested(&parts))
}

/// A type that a signature names.
fn named_type(tables: &Tables, token: u32) -> Option<String> {
    match token >> 24 {
        0x01 => tables.foreign_type_name(token),
        0x02 => type_name(tables, token),
        _ => None,
    }
}

/// A class with its type arguments and array brackets. What .NET doesn't say is shown as `?`. The modules that it rests on go into `modules`.
pub fn class_name(info: Info, class: usize, modules: &mut Vec<usize>) -> String {
    names::clean(&class_name_at(info, class, 0, modules))
}

fn class_name_at(info: Info, class: usize, depth: usize, modules: &mut Vec<usize>) -> String {
    let unknown = || "?".to_string();
    if class == 0 || depth > limits::NESTED_TYPES {
        return unknown();
    }
    if let Some((code, element, rank)) = info.array(class) {
        let element = match element {
            0 => u8::try_from(code)
                .ok()
                .and_then(signature::simple)
                .map_or_else(unknown, str::to_string),
            element => class_name_at(info, element, depth + 1, modules),
        };
        return names::array(&element, rank);
    }
    let Some(c) = info.class(class) else { return unknown() };
    if !modules.contains(&c.module) {
        modules.push(c.module);
    }
    let name = info.tables(c.module).and_then(|t| type_name(&t, c.token)).unwrap_or_else(unknown);
    let arguments: Vec<String> = c.arguments.iter().map(|&a| class_name_at(info, a, depth + 1, modules)).collect();
    names::with_arguments(&name, &arguments)
}

/// A module as the person knows it: its path, or the name of one that the program made in memory.
pub fn module_name(info: Info, module: usize) -> Option<String> {
    let path = info.module_path(module).filter(|p| !p.is_empty());
    path.or_else(|| info.tables(module)?.module_name())
}

/// A method's name with its type and parameters.
pub fn method_name(info: Info, function: &super::com::Function) -> MethodName {
    let mut modules = vec![function.module];
    let Some(tables) = info.tables(function.module) else {
        return MethodName {
            of: String::new(),
            name: "?".to_string(),
            modules,
        };
    };
    let Some((of, name, bytes)) = tables.method(function.token) else {
        return MethodName {
            of: String::new(),
            name: format!("?{:#x}", function.token),
            modules,
        };
    };
    // With the class the name has its type arguments; for code that several types share .NET names no class.
    let of = match function.class {
        0 => type_name(&tables, of).unwrap_or_default(),
        class => class_name(info, class, &mut modules),
    };
    let arguments: Vec<String> = function.arguments.iter().map(|&a| class_name(info, a, &mut modules)).collect();
    let signature = signature::parse(&bytes).ok();
    let name = names::method(&of, &name, &arguments, signature.as_ref(), &|token| named_type(&tables, token));
    MethodName { of, name, modules }
}

/// The field at a place in an object of a class: its own or one of its base classes.
pub fn field_name(info: Info, class: usize, place: u32) -> Option<String> {
    let mut at = class;
    for _ in 0..limits::OUTER_TYPES {
        let c = info.class(at)?;
        if let Some([token, _]) = info.fields(at).into_iter().flatten().find(|f| f[1] == place) {
            return info.tables(c.module)?.field_name(token);
        }
        if c.parent == 0 {
            return None;
        }
        at = c.parent;
    }
    None
}
