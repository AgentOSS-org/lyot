//! Shortening inboxes is intentionally schema-specific. Never suppress a new
//! warning, error or attachment that the preset does not know how to display.
use super::{Profile, document::Node, escape_controls};
use std::collections::BTreeMap;

fn schema_error() -> String {
    "Expected an inbox with conversations, in, messages, from, body and left.messages. Use compact to preserve an unfamiliar schema.".into()
}

fn object<'a>(
    node: &'a Node<'a>,
    allowed: &[&str],
) -> Result<&'a BTreeMap<String, Node<'a>>, String> {
    if let Node::Object(map) = node
        && map.keys().all(|name| allowed.contains(&name.as_str()))
    {
        return Ok(map);
    }
    Err(schema_error())
}

fn array<'a>(node: Option<&'a Node<'a>>) -> Result<&'a [Node<'a>], String> {
    match node {
        Some(Node::Array(items)) => Ok(items),
        _ => Err(schema_error()),
    }
}

fn integer(node: Option<&Node<'_>>) -> Result<u64, String> {
    if let Some(Node::Literal(n)) = node
        && let Ok(value) = n.get().parse::<u64>()
    {
        return Ok(value);
    }
    Err("Chat requires unsigned 64-bit integers for message counts and metadata. Use compact for larger IDs or other values.".into())
}

fn label<'a>(node: Option<&'a Node<'a>>) -> Result<&'a str, String> {
    if let Some(Node::Text(text)) = node
        && !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || "@#._-".contains(c))
    {
        return Ok(text);
    }
    Err(
        "A thread or sender label is missing or unsupported. Use compact for free-form names."
            .into(),
    )
}

fn optional_count(node: Option<&Node<'_>>, required: bool) -> Result<Option<u64>, String> {
    match node {
        None => {
            if required {
                Err(
                    "Requested chat metadata is missing. Check keep against the saved input."
                        .into(),
                )
            } else {
                Ok(None)
            }
        }
        Some(Node::Literal(value)) if value.get() == "null" && !required => Ok(None),
        _ => integer(node).map(Some),
    }
}

pub(super) fn render(doc: &Node<'_>, p: &Profile) -> Result<String, String> {
    let inbox = object(doc, &["conversations", "left"])?;
    let threads = array(inbox.get("conversations"))?;
    let left = object(
        inbox.get("left").ok_or_else(schema_error)?,
        &["messages", "tokens"],
    )?;
    let remainder = integer(left.get("messages"))?;
    optional_count(left.get("tokens"), false)?;
    let mut lines = Vec::new();
    for (i, thread) in threads.iter().enumerate() {
        let thread = object(thread, &["in", "messages"])?;
        let name = label(thread.get("in"))?;
        let messages = array(thread.get("messages"))?;
        if threads.len() > 1
            || messages.is_empty()
            || messages
                .iter()
                .any(|m| !matches!(m.field("from"),Some(Node::Text(sender)) if sender==name))
        {
            lines.push(format!("[{name}]"));
        }
        if messages.is_empty() {
            lines.push("[no messages]".into());
        }
        for (j, message) in messages.iter().enumerate() {
            let msg = object(message, &["from", "body", "id", "age_s", "tokens"])?;
            let from = label(msg.get("from"))?;
            let Some(Node::Text(body)) = msg.get("body") else {
                return Err(format!(
                    "Expected a text body in conversation {}, message {}. Check the saved response.",
                    i + 1,
                    j + 1
                ));
            };
            let mut prefix = String::new();
            for key in ["id", "age_s", "tokens"] {
                let requested = p.keep.iter().any(|s| s == key);
                if let Some(n) = optional_count(msg.get(key), requested)?
                    && requested
                {
                    if key == "id" {
                        prefix.push_str(&format!("#{n} "));
                    } else {
                        prefix.push_str(&format!("{key}={n} "));
                    }
                }
            }
            let body = escape_controls(&body.replace('\\', "\\\\"));
            lines.push(format!("{prefix}{from}: {body}"));
        }
    }
    if lines.is_empty() {
        lines.push("[no messages]".into());
    }
    match remainder {
        0 => (),
        1 => lines.push("[1 more message]".into()),
        n => lines.push(format!("[{n} more messages]")),
    }
    Ok(lines.join("\n"))
}
