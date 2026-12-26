//! v2 messages, as far as Java reads them: only the code of each segment, for a logical model that
//! no published package has.

use super::{Fragment, Parsed, Result, NO_PATH};
use crate::context::Context;
use crate::element::{Element, Format, Id, Property, Tree};
use std::sync::Arc;

const MODEL: &str = "http://hl7.org/fhir/v2/StructureDefinition/Message";

struct Reader<'a> {
    units: &'a [u16],
    at: usize,
}

impl Reader<'_> {
    fn finished(&self) -> bool {
        self.at >= self.units.len()
    }

    fn peek(&self) -> Result<u16> {
        self.units.get(self.at).copied().ok_or_else(|| "Cannot peek".into())
    }

    fn read(&mut self) -> Result<u16> {
        let unit = self.units.get(self.at).copied().ok_or("No more content to read")?;
        self.at += 1;
        Ok(unit)
    }

    fn read_text(&mut self, length: usize) -> Result<String> {
        let units = (0..length).map(|_| self.read()).collect::<Result<Vec<u16>>>()?;
        Ok(String::from_utf16_lossy(&units))
    }

    fn at_line_end(&self) -> Result<bool> {
        Ok(matches!(self.peek()?, 10 | 13))
    }

    fn skip_line_end(&mut self) {
        while matches!(self.peek(), Ok(10 | 13)) {
            self.at += 1;
        }
    }
}

/// Delimiters of fields, components, repetitions, escapes and subcomponents, from the start of the
/// message.
fn delimiters(units: &[u16]) -> Result<[u16; 5]> {
    let mut reader = Reader { units, at: 0 };
    reader.skip_line_end();
    let name = reader.read_text(3)?;
    if name != "MSH" && name != "FHS" {
        return Err(format!("Found '{name}' looking for 'MSH' or 'FHS'"));
    }
    let mut all = [b'|', b'^', b'~', b'\\', b'&'].map(u16::from);
    all[0] = reader.read()?;
    for i in 1..5 {
        if reader.peek()? != all[0] {
            all[i] = reader.read()?;
        }
    }
    let [field, component, repetition, escape, subcomponent] = all;
    let rules = [
        (component, field, "CPComponent and CPField"),
        (subcomponent, field, "CPSubComponent and CPField"),
        (subcomponent, component, "CPSubComponent and CPComponent"),
        (repetition, field, "Repetition and CPField"),
        (repetition, component, "Repetition and CPComponent"),
        (repetition, subcomponent, "Repetition and CPSubComponent"),
        (escape, field, "Escape and CPField"),
        (escape, component, "Escape and CPComponent"),
        (escape, subcomponent, "Escape and CPSubComponent"),
        (escape, repetition, "Escape and Repetition"),
    ];
    match rules.iter().find(|(a, b, _)| a == b) {
        None => Ok(all),
        Some((c, _, uses)) => {
            let c = String::from_utf16_lossy(&[*c]);
            Err(format!("Delimiter Error: \"{c}\" is used for both {uses}"))
        }
    }
}

pub fn parse(context: &Context, content: &[u8]) -> Result<Parsed> {
    let model = context.fetch_structure(MODEL, None).ok_or_else(|| {
        let call = "org.hl7.fhir.model.core.StructureDefinition.getSnapshot()";
        format!("Cannot invoke \"{call}\" because \"sd\" is null")
    })?;
    // Java decodes the message as ASCII.
    let units: Vec<u16> = content.iter().map(|b| if *b < 128 { (*b).into() } else { 0xfffd }).collect();
    let field = delimiters(&units)?[0];
    let mut tree = Tree { format: Format::VerticalBar, ..Tree::default() };
    let root = Property::root(model).ok_or("Index 0 out of bounds for length 0")?;
    let message = tree.add(None, Element::new("Message", root).at(0, 0, NO_PATH));
    let mut reader = Reader { units: &units, at: 0 };
    while !reader.finished() {
        let segment = add(context, &mut tree, message, "segment")?;
        let code = add(context, &mut tree, segment, "code")?;
        tree[code].value = Some(reader.read_text(3)?);
        while !reader.finished() && !reader.at_line_end()? {
            // Java does not read fields yet, so there is nothing before the next delimiter.
            if reader.read()? != field {
                return Err("Expected to find field delimiter".into());
            }
        }
        reader.skip_line_end();
    }
    let mut fragment = Fragment::focus("hl7", content);
    fragment.tree = Some(tree);
    Ok(Parsed::one(fragment))
}

fn add(context: &Context, tree: &mut Tree, parent: Id, name: &str) -> Result<Id> {
    let element = &tree[parent];
    let properties = element.property.children(context, &element.name, None)?;
    let found: Option<&Arc<Property>> = properties.iter().find(|p| p.name() == name);
    // Own text: the names are those of the model.
    let property = found.ok_or_else(|| format!("no element {name} in the logical model"))?.clone();
    Ok(tree.add(Some(parent), Element::new(name, property).at(0, 0, NO_PATH)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(source: &str) -> Result<[u16; 5]> {
        delimiters(&source.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn reads_delimiters() {
        assert_eq!(read("\r\nMSH|^~\\&|a").unwrap(), [b'|', b'^', b'~', b'\\', b'&'].map(u16::from));
        assert_eq!(read("FHS$*$").unwrap()[..2], [b'$', b'*'].map(u16::from));
        assert_eq!(read("PID|").unwrap_err(), "Found 'PID' looking for 'MSH' or 'FHS'");
        let same = "Delimiter Error: \"&\" is used for both Escape and CPSubComponent";
        assert_eq!(read("MSH|^~&&|").unwrap_err(), same);
        assert_eq!(read("MSH|^").unwrap_err(), "Cannot peek");
    }
}
