//! Form data as XFDF (#123): `<fields><field name="a"><field name="b"><value>…</value></field>
//! </field></fields>`, the names nested by the dots of the fully qualified name. A document type is
//! refused (no entity is ever expanded). Characters XML cannot carry are left out of what is written.

use super::formdata::{Entry, FormData, FormDataError, MAX_DEPTH, MAX_FIELDS, Node, Read};
use super::xfdf::escape;

const NAMESPACE: &str = "http://ns.adobe.com/xfdf/";

pub fn write(data: &FormData) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"{NAMESPACE}\" xml:space=\"preserve\">\n<fields>\n"
    );
    for node in &Node::tree(data).kids {
        field(&mut out, node);
    }
    out.push_str("</fields>\n</xfdf>\n");
    out
}

fn field(out: &mut String, node: &Node) {
    out.push_str("<field name=\"");
    out.push_str(&escape(&node.name));
    out.push_str("\">");
    for value in node.values.iter().flatten() {
        out.push_str("<value>");
        out.push_str(&escape(value));
        out.push_str("</value>");
    }
    if !node.kids.is_empty() {
        out.push('\n');
        for kid in &node.kids {
            field(out, kid);
        }
    }
    out.push_str("</field>\n");
}

pub fn read(bytes: &[u8]) -> Result<Read, FormDataError> {
    let text = std::str::from_utf8(bytes).map_err(|_| FormDataError::NotFormData)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // The default options refuse a document type.
    let tree = roxmltree::Document::parse(text).map_err(|_| FormDataError::NotFormData)?;
    let root = tree.root_element();
    if root.tag_name().name() != "xfdf" {
        return Err(FormDataError::NotFormData);
    }
    let mut data = FormData::default();
    let fields = root
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "fields");
    for list in fields {
        for node in list
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "field")
        {
            walk(node, "", 0, &mut data)?;
        }
    }
    Ok(Read {
        data,
        extra_rows: 0,
    })
}

fn walk(
    node: roxmltree::Node<'_, '_>,
    parent: &str,
    depth: usize,
    out: &mut FormData,
) -> Result<(), FormDataError> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    if out.entries.len() >= MAX_FIELDS {
        return Err(FormDataError::TooLarge);
    }
    let part = node.attribute("name").unwrap_or_default();
    let name = if parent.is_empty() {
        part.to_owned()
    } else {
        format!("{parent}.{part}")
    };
    let values: Vec<String> = node
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "value")
        .map(|v| {
            v.children()
                .filter(|t| t.is_text())
                .filter_map(|t| t.text())
                .collect::<String>()
        })
        .collect();
    let kids: Vec<_> = node
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "field")
        .collect();
    // A field with children and no value of its own is only the name of a group.
    if !values.is_empty() || kids.is_empty() {
        out.entries.push(Entry {
            name: name.clone(),
            values,
            button: false,
        });
    }
    for kid in kids {
        walk(kid, &name, depth + 1, out)?;
    }
    Ok(())
}
