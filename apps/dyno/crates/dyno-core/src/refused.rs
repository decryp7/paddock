//! Why a form was refused, and in which of its fields: the window puts the words there, and nobody has to search a message for a field.

/// What is wrong with an input. `F` names the fields of its form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused<F> {
    /// The field. `None`: it is about the whole.
    pub field: Option<F>,
    /// What to do about it.
    pub why: String,
}

impl<F> Refused<F> {
    /// One field is wrong.
    pub fn at(field: F, why: impl Into<String>) -> Self {
        Self {
            field: Some(field),
            why: why.into(),
        }
    }

    /// The whole is wrong.
    pub fn whole(why: impl Into<String>) -> Self {
        Self {
            field: None,
            why: why.into(),
        }
    }
}
