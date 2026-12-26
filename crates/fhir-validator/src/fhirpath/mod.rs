//! FHIRPath: parsing, static type checking and evaluation, as Java's `FHIRPathEngine` does them.
//!
//! An [`Engine`] holds the definitions, settings and caches. Expressions are parsed once and can then
//! be evaluated or checked many times:
//!
//! ```ignore
//! let engine = Engine::new(context);
//! let expression = engine.parse("name.exists()", &host)?;
//! let focus = Focus::new(Item::element(tree.clone(), id), resource, root);
//! let (holds, log) = engine.evaluate_to_bool(&expression, &focus, &host)?;
//! ```

mod check;
pub mod decimal;
pub mod discriminator;
mod document;
pub mod engine;
pub mod error;
mod eval;
pub mod fixer;
mod functions;
pub mod host;
mod index;
pub mod item;
pub mod kept;
pub mod lexer;
pub mod model;
pub mod node;
mod ops;
pub mod parser;
pub mod regex;
pub mod temporal;
pub mod text;
pub mod types;
pub mod ucum;

pub use engine::{Checked, Engine, Focus, Outcome, Settings, Warning};
pub use error::{Error, Location, Result};
pub use functions::parse_quantity;
pub use host::{Host, NoHost};
pub use item::Item;
pub use kept::Kept;
pub use node::Expression;
pub use types::TypeDetails;
