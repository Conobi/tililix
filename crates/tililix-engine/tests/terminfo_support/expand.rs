//! A terminfo string expander for tests: the `%` language of terminfo(5), enough for every
//! capability in the committed entry and the standard operators besides.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Val {
    Int(i64),
    Str(String),
}

impl Val {
    fn int(&self) -> i64 {
        match self {
            Val::Int(n) => *n,
            Val::Str(_) => 0,
        }
    }
}

/// Expands `cap` with `params` (`p1` is `params[0]`). Padding `$<..>` is dropped.
pub fn expand(cap: &[u8], params: &[Val]) -> Result<Vec<u8>, String> {
    let mut p: Vec<Val> = params.to_vec();
    p.resize(9, Val::Int(0));
    let mut stack: Vec<Val> = Vec::new();
    let mut out = Vec::new();
    let mut i = 0;
    // `%?` conditions, one entry per nesting level: skipping now, a branch already taken, and
    // opened inside a skipped branch (nothing in it runs, its conditions pop nothing).
    let mut skip: Vec<(bool, bool, bool)> = Vec::new();
    let skipping = |s: &Vec<(bool, bool, bool)>| s.iter().any(|(now, _, _)| *now);
    while i < cap.len() {
        let b = cap[i];
        if b == b'$' && cap.get(i + 1) == Some(&b'<') {
            while i < cap.len() && cap[i] != b'>' {
                i += 1;
            }
            i += 1;
            continue;
        }
        if b != b'%' {
            if !skipping(&skip) {
                out.push(b);
            }
            i += 1;
            continue;
        }
        i += 1;
        let op = *cap.get(i).ok_or("dangling %")?;
        i += 1;
        match op {
            b'?' => {
                let dead = skipping(&skip);
                skip.push((dead, dead, dead));
            }
            b't' => {
                if let Some(top) = skip.last_mut() {
                    if !top.2 {
                        let cond = stack.pop().map_or(0, |v| v.int()) != 0;
                        if top.1 {
                            top.0 = true;
                        } else {
                            top.0 = !cond;
                            top.1 = cond;
                        }
                    }
                }
            }
            b'e' => {
                // Else, or the start of the next `%e cond %t` link: run it only if no branch ran.
                if let Some(top) = skip.last_mut() {
                    if !top.2 {
                        top.0 = top.1;
                    }
                }
            }
            b';' => {
                skip.pop();
            }
            _ if skipping(&skip) => {
                // Operators inside a skipped branch still consume their literal arguments.
                match op {
                    b'{' => {
                        while i < cap.len() && cap[i] != b'}' {
                            i += 1;
                        }
                    }
                    b'\'' => i += 2,
                    b'p' => i += 1,
                    _ => {}
                }
                if op == b'{' {
                    i += 1;
                }
            }
            b'%' => out.push(b'%'),
            b'p' => {
                let n = usize::from(cap.get(i).ok_or("p needs a digit")? - b'0');
                i += 1;
                stack.push(
                    p.get(n.wrapping_sub(1))
                        .cloned()
                        .ok_or("bad parameter number")?,
                );
            }
            b'i' => {
                for slot in p.iter_mut().take(2) {
                    if let Val::Int(n) = slot {
                        *n += 1;
                    }
                }
            }
            b'{' => {
                let end = cap[i..]
                    .iter()
                    .position(|c| *c == b'}')
                    .ok_or("unclosed %{")?;
                let n: i64 = std::str::from_utf8(&cap[i..i + end])
                    .map_err(|e| e.to_string())?
                    .parse()
                    .map_err(|e: std::num::ParseIntError| e.to_string())?;
                stack.push(Val::Int(n));
                i += end + 1;
            }
            b'\'' => {
                stack.push(Val::Int(i64::from(*cap.get(i).ok_or("%' needs a char")?)));
                i += 2;
            }
            b'd' => {
                out.extend_from_slice(stack.pop().map_or(0, |v| v.int()).to_string().as_bytes())
            }
            b'c' => out.push(u8::try_from(stack.pop().map_or(0, |v| v.int())).unwrap_or(0)),
            b's' => match stack.pop() {
                Some(Val::Str(s)) => out.extend_from_slice(s.as_bytes()),
                Some(Val::Int(n)) => out.extend_from_slice(n.to_string().as_bytes()),
                None => {}
            },
            b'+' | b'-' | b'*' | b'/' | b'm' | b'&' | b'|' | b'^' | b'=' | b'>' | b'<' | b'A'
            | b'O' => {
                let (b, a) = (
                    stack.pop().map_or(0, |v| v.int()),
                    stack.pop().map_or(0, |v| v.int()),
                );
                stack.push(Val::Int(match op {
                    b'+' => a + b,
                    b'-' => a - b,
                    b'*' => a * b,
                    b'/' => {
                        if b == 0 {
                            0
                        } else {
                            a / b
                        }
                    }
                    b'm' => {
                        if b == 0 {
                            0
                        } else {
                            a % b
                        }
                    }
                    b'&' => a & b,
                    b'|' => a | b,
                    b'^' => a ^ b,
                    b'=' => i64::from(a == b),
                    b'>' => i64::from(a > b),
                    b'<' => i64::from(a < b),
                    b'A' => i64::from(a != 0 && b != 0),
                    _ => i64::from(a != 0 || b != 0),
                }));
            }
            b'!' => {
                let a = stack.pop().map_or(0, |v| v.int());
                stack.push(Val::Int(i64::from(a == 0)));
            }
            b'~' => {
                let a = stack.pop().map_or(0, |v| v.int());
                stack.push(Val::Int(!a));
            }
            b'0'..=b'9' | b'.' | b':' | b'X' | b'x' | b'o' => {
                // printf form `%[flags][width][.prec](d|o|x|X|s)`: only widths and X, x, d, o are used.
                let start = i - 1;
                let mut j = start + 1;
                while j < cap.len() && !matches!(cap[j], b'd' | b'o' | b'x' | b'X' | b's') {
                    j += 1;
                }
                let spec = std::str::from_utf8(&cap[start..=j.min(cap.len() - 1)])
                    .map_err(|e| e.to_string())?;
                let n = stack.pop().map_or(0, |v| v.int());
                let (width, prec) = parse_width(&spec[..spec.len() - 1]);
                let digits = match cap[j] {
                    b'o' => format!("{n:o}"),
                    b'x' => format!("{n:x}"),
                    b'X' => format!("{n:X}"),
                    _ => n.to_string(),
                };
                let digits = if digits.len() < prec {
                    format!("{digits:0>prec$}")
                } else {
                    digits
                };
                out.extend_from_slice(format!("{digits:>width$}").as_bytes());
                i = j + 1;
            }
            other => return Err(format!("unknown operator %{}", other as char)),
        }
    }
    Ok(out)
}

fn parse_width(spec: &str) -> (usize, usize) {
    let spec = spec.trim_start_matches([':', '-', '+', ' ', '#']);
    let (w, p) = spec.split_once('.').unwrap_or((spec, ""));
    (w.parse().unwrap_or(0), p.parse().unwrap_or(0))
}
