// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Tensors out of a file that `torch.save` wrote: a ZIP archive without compression, in which `data.pkl` (a pickle)
//! describes the tensors and `data/<n>` holds their numbers.

use std::collections::HashMap;

pub struct Tensor {
    pub shape: Vec<usize>,
    pub values: Vec<f32>,
}

fn number(b: &[u8], at: usize, size: usize) -> Result<usize, String> {
    let bytes = b.get(at..at + size).ok_or("the archive is cut off")?;
    Ok(bytes.iter().rev().fold(0, |n, &b| n << 8 | b as usize))
}

/// The files of the archive.
fn files(zip: &[u8]) -> Result<HashMap<String, &[u8]>, String> {
    let end = zip.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or("weights.pt is not a ZIP archive")?;
    let (count, mut at) = (number(zip, end + 10, 2)?, number(zip, end + 16, 4)?);
    let mut out = HashMap::new();
    for _ in 0..count {
        if zip.get(at..at + 4) != Some(b"PK\x01\x02") || number(zip, at + 10, 2)? != 0 {
            return Err("an archive that is compressed or too large".into());
        }
        let size = number(zip, at + 20, 4)?;
        let [name, extra, comment] = [28, 30, 32].map(|o| number(zip, at + o, 2).unwrap_or(0));
        let header = number(zip, at + 42, 4)?;
        let text = String::from_utf8_lossy(zip.get(at + 46..at + 46 + name).ok_or("the archive is cut off")?).into_owned();
        let start = header + 30 + number(zip, header + 26, 2)? + number(zip, header + 28, 2)?;
        out.insert(text, zip.get(start..start + size).ok_or("the archive is cut off")?);
        at += 46 + name + extra + comment;
    }
    Ok(out)
}

/// The few kinds of values that occur in a pickled dictionary of tensors.
#[derive(Clone, Debug)]
enum Value {
    Mark,
    None,
    Number(i64),
    Text(String),
    Tuple(Vec<Value>),
    Dict(Vec<(Value, Value)>),
    /// The name of a class or function.
    Global(String),
    Tensor { storage: String, offset: usize, shape: Vec<usize>, strides: Vec<usize> },
}

fn call(function: &Value, arguments: Vec<Value>) -> Result<Value, String> {
    let Value::Global(name) = function else { return Err("a pickle of an unknown kind".into()) };
    match (name.as_str(), &arguments[..]) {
        ("collections OrderedDict", []) => Ok(Value::Dict(Vec::new())),
        ("torch._utils _rebuild_tensor_v2", [Value::Tuple(storage), Value::Number(offset), shape, strides, ..]) => {
            // ("storage", class, key, device, number of values)
            let [_, Value::Global(kind), Value::Text(key), ..] = &storage[..] else {
                return Err("a tensor without storage".into());
            };
            if kind != "torch FloatStorage" {
                return Err(format!("a tensor of the type {kind}"));
            }
            let sizes = |v: &Value| match v {
                Value::Tuple(t) => (t.iter())
                    .map(|n| if let Value::Number(n) = n { usize::try_from(*n).ok() } else { None })
                    .collect::<Option<Vec<usize>>>(),
                _ => None,
            };
            let (Some(shape), Some(strides)) = (sizes(shape), sizes(strides)) else {
                return Err("a tensor without a shape".into());
            };
            Ok(Value::Tensor { storage: key.clone(), offset: *offset as usize, shape, strides })
        }
        _ => Err(format!("the pickle calls {name}")),
    }
}

/// Runs the pickle: a small stack machine. Only what `torch.save` writes for a state_dict is understood; nothing of
/// what the pickle names is ever executed.
fn unpickle(b: &[u8]) -> Result<Value, String> {
    let mut stack: Vec<Value> = Vec::new();
    let mut memo: HashMap<usize, Value> = HashMap::new();
    let mut at = 0;
    let odd = || "a pickle of an unknown kind".to_string();
    let to_mark = |stack: &mut Vec<Value>| {
        let mark = stack.iter().rposition(|v| matches!(v, Value::Mark)).ok_or_else(odd)?;
        let items = stack.split_off(mark + 1);
        stack.pop();
        Ok::<_, String>(items)
    };
    loop {
        let code = *b.get(at).ok_or("the pickle is cut off")?;
        at += 1;
        match code {
            0x80 => at += 1,
            b'c' => {
                let mut line = || -> Result<String, String> {
                    let end = b[at..].iter().position(|&c| c == b'\n').ok_or("the pickle is cut off")?;
                    let text = String::from_utf8_lossy(&b[at..at + end]).into_owned();
                    at += end + 1;
                    Ok(text)
                };
                let (module, name) = (line()?, line()?);
                stack.push(Value::Global(format!("{module} {name}")));
            }
            b'q' => {
                memo.insert(number(b, at, 1)?, stack.last().ok_or_else(odd)?.clone());
                at += 1;
            }
            b'r' => {
                memo.insert(number(b, at, 4)?, stack.last().ok_or_else(odd)?.clone());
                at += 4;
            }
            b'h' => {
                stack.push(memo.get(&number(b, at, 1)?).ok_or_else(odd)?.clone());
                at += 1;
            }
            b'j' => {
                stack.push(memo.get(&number(b, at, 4)?).ok_or_else(odd)?.clone());
                at += 4;
            }
            b'(' => stack.push(Value::Mark),
            b')' => stack.push(Value::Tuple(Vec::new())),
            b'}' => stack.push(Value::Dict(Vec::new())),
            b'N' => stack.push(Value::None),
            0x88 | 0x89 => stack.push(Value::Number(i64::from(code == 0x88))),
            b'K' | b'M' | b'J' => {
                let size = match code {
                    b'K' => 1,
                    b'M' => 2,
                    _ => 4,
                };
                stack.push(Value::Number(number(b, at, size)? as i64));
                at += size;
            }
            0x8A => {
                let size = number(b, at, 1)?;
                if size > 7 {
                    return Err(odd());
                }
                stack.push(Value::Number(number(b, at + 1, size)? as i64));
                at += 1 + size;
            }
            b'X' => {
                let size = number(b, at, 4)?;
                let text = b.get(at + 4..at + 4 + size).ok_or("the pickle is cut off")?;
                stack.push(Value::Text(String::from_utf8_lossy(text).into_owned()));
                at += 4 + size;
            }
            b't' => {
                let items = to_mark(&mut stack)?;
                stack.push(Value::Tuple(items));
            }
            0x85..=0x87 => {
                let from = stack.len().checked_sub(code as usize - 0x84).ok_or_else(odd)?;
                let items = stack.split_off(from);
                stack.push(Value::Tuple(items));
            }
            b's' | b'u' => {
                let items = if code == b'u' {
                    to_mark(&mut stack)?
                } else {
                    let from = stack.len().checked_sub(2).ok_or_else(odd)?;
                    stack.split_off(from)
                };
                let Some(Value::Dict(dict)) = stack.last_mut() else { return Err(odd()) };
                let mut items = items.into_iter();
                while let (Some(key), Some(value)) = (items.next(), items.next()) {
                    dict.push((key, value));
                }
            }
            // The storage of a tensor is a "persistent id": a tuple that stays as it is.
            b'Q' => {}
            b'R' => {
                let (Some(Value::Tuple(arguments)), Some(function)) = (stack.pop(), stack.pop()) else { return Err(odd()) };
                stack.push(call(&function, arguments)?);
            }
            // Attributes of the dictionary (`_metadata`), which say nothing about the numbers.
            b'b' => {
                stack.pop();
            }
            b'.' => return stack.pop().ok_or_else(odd),
            _ => return Err(format!("the pickle has the unknown code {code:#x}")),
        }
    }
}

pub fn tensors(archive: &[u8]) -> Result<HashMap<String, Tensor>, String> {
    let files = files(archive)?;
    let (name, pickle) = files.iter().find(|(name, _)| name.ends_with("/data.pkl")).ok_or("no data.pkl in weights.pt")?;
    let folder = name.trim_end_matches("data.pkl");
    if files.get(&format!("{folder}byteorder")).is_some_and(|order| *order != b"little") {
        return Err("weights.pt is not little endian".into());
    }
    let Value::Dict(entries) = unpickle(pickle)? else { return Err("weights.pt is not a dictionary".into()) };
    let mut out = HashMap::new();
    for (key, value) in entries {
        let (Value::Text(name), Value::Tensor { storage, offset, shape, strides }) = (key, value) else {
            return Err("weights.pt holds something else than tensors".into());
        };
        let mut dense = 1;
        for (size, stride) in shape.iter().zip(&strides).rev() {
            if *stride != dense {
                return Err(format!("{name} is not stored in order"));
            }
            dense *= size;
        }
        let data = files.get(&format!("{folder}data/{storage}")).ok_or_else(|| format!("no numbers for {name}"))?;
        let bytes = data.get(offset * 4..(offset + dense) * 4).ok_or_else(|| format!("{name} is cut off"))?;
        let values = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        out.insert(name, Tensor { shape, values });
    }
    Ok(out)
}
