//! Deterministic block rendering. The block lives in one zeroized buffer whose exact size is
//! counted first, so resolved values are never copied by a reallocation.
use super::{valid_name, LineEnding, ServerSpec, ServerTransport, TomlError, MAX_FILE_BYTES};
use zeroize::Zeroizing;

type Pair = (zeroize::Zeroizing<String>, zeroize::Zeroizing<String>);

trait Sink {
    fn put(&mut self, bytes: &[u8]);
}
struct Count(usize);
impl Sink for Count {
    fn put(&mut self, bytes: &[u8]) {
        self.0 += bytes.len();
    }
}
impl Sink for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

/// Render the servers as consecutive tables. An empty list renders no bytes.
pub(super) fn render(
    servers: &[ServerSpec],
    ending: LineEnding,
) -> Result<Zeroizing<Vec<u8>>, TomlError> {
    let mut order: Vec<&ServerSpec> = servers.iter().collect();
    order.sort_by(|a, b| a.name.cmp(&b.name));
    for (index, server) in order.iter().enumerate() {
        if !valid_name(&server.name) {
            return Err(TomlError::InvalidName);
        }
        if index > 0 && order[index - 1].name == server.name {
            return Err(TomlError::Duplicate);
        }
    }
    let mut count = Count(0);
    write_all(&order, ending, &mut count)?;
    if count.0 > MAX_FILE_BYTES {
        return Err(TomlError::TooLarge);
    }
    let mut out = Zeroizing::new(Vec::with_capacity(count.0));
    write_all(&order, ending, &mut *out)?;
    Ok(out)
}

fn sorted(pairs: &[Pair]) -> Result<Vec<&Pair>, TomlError> {
    let mut refs: Vec<&Pair> = pairs.iter().collect();
    refs.sort_by(|a, b| a.0.cmp(&b.0));
    if refs.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err(TomlError::Duplicate);
    }
    Ok(refs)
}

fn write_all<S: Sink>(
    servers: &[&ServerSpec],
    ending: LineEnding,
    out: &mut S,
) -> Result<(), TomlError> {
    let eol = ending.bytes();
    let mut first = true;
    let mut separate = |out: &mut S| {
        if !first {
            out.put(eol);
        }
        first = false;
    };
    for server in servers {
        separate(out);
        out.put(b"[mcp_servers.");
        out.put(server.name.as_bytes());
        out.put(b"]");
        out.put(eol);
        let (sub, pairs) = match &server.transport {
            ServerTransport::Stdio { command, args, env } => {
                out.put(b"command = ");
                string(out, command);
                out.put(eol);
                if !args.is_empty() {
                    out.put(b"args = [");
                    for (index, arg) in args.iter().enumerate() {
                        if index > 0 {
                            out.put(b", ");
                        }
                        string(out, arg);
                    }
                    out.put(b"]");
                    out.put(eol);
                }
                ("env", env)
            }
            ServerTransport::Http { url, headers } => {
                out.put(b"url = ");
                string(out, url);
                out.put(eol);
                ("http_headers", headers)
            }
        };
        if !pairs.is_empty() {
            let pairs = sorted(pairs)?;
            separate(out);
            out.put(b"[mcp_servers.");
            out.put(server.name.as_bytes());
            out.put(b".");
            out.put(sub.as_bytes());
            out.put(b"]");
            out.put(eol);
            for (key, value) in pairs {
                string(out, key);
                out.put(b" = ");
                string(out, value);
                out.put(eol);
            }
        }
    }
    Ok(())
}

/// TOML basic string: escapes `"`, `\` and U+0000 to U+001F, U+007F.
fn string<S: Sink>(out: &mut S, value: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.put(b"\"");
    let mut run = 0;
    for (index, c) in value.char_indices() {
        let escaped: &[u8] = match c {
            '"' => b"\\\"",
            '\\' => b"\\\\",
            '\u{8}' => b"\\b",
            '\t' => b"\\t",
            '\n' => b"\\n",
            '\u{c}' => b"\\f",
            '\r' => b"\\r",
            '\0'..='\u{1f}' | '\u{7f}' => {
                out.put(&value.as_bytes()[run..index]);
                run = index + 1;
                let code = c as usize;
                out.put(&[b'\\', b'u', b'0', b'0', HEX[code >> 4], HEX[code & 15]]);
                continue;
            }
            _ => continue,
        };
        out.put(&value.as_bytes()[run..index]);
        run = index + 1;
        out.put(escaped);
    }
    out.put(&value.as_bytes()[run..]);
    out.put(b"\"");
}
