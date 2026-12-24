//! Questionnaire and QuestionnaireResponse, from Java's `QuestionnaireValidator` and
//! `EnableWhenEvaluator`.
//!
//! [`definition`] checks a questionnaire, and [`response`] a response against its questionnaire:
//! which items it has, then with [`answers`] and [`options`] what they hold. [`enable_when`] decides
//! which items apply.

mod answers;
mod current;
mod definition;
mod enable_when;
mod launch;
mod model;
mod options;
mod response;
