// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The parts of a SentencePiece model (protocol buffers, `sentencepiece_model.proto`) that `ime-lm` needs.

use ime_lm::convert::Piece;

enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

/// The fields of one message.
fn fields(mut b: &[u8]) -> Result<Vec<(u64, Value<'_>)>, String> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let key = varint(&mut b)?;
        let mut bytes = |n: usize| {
            let (now, later) = b.split_at_checked(n).ok_or("the tokenizer is cut off")?;
            b = later;
            Ok::<_, String>(now)
        };
        let value = match key & 7 {
            0 => Value::Number(varint(&mut b)?),
            1 => Value::Bytes(bytes(8)?),
            5 => Value::Bytes(bytes(4)?),
            2 => {
                let n = varint(&mut b)? as usize;
                let (now, later) = b.split_at_checked(n).ok_or("the tokenizer is cut off")?;
                b = later;
                Value::Bytes(now)
            }
            _ => return Err("the tokenizer is not a protocol buffer".into()),
        };
        out.push((key >> 3, value));
    }
    Ok(out)
}

fn varint(b: &mut &[u8]) -> Result<u64, String> {
    let mut value = 0;
    for i in 0..10 {
        let (&byte, rest) = b.split_first().ok_or("the tokenizer is cut off")?;
        *b = rest;
        value |= u64::from(byte & 0x7F) << (7 * i);
        if byte < 0x80 {
            return Ok(value);
        }
    }
    Err("the tokenizer is not a protocol buffer".into())
}

pub fn read(model: &[u8]) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let (mut unigram, mut byte_fallback) = (true, false);
    // Defaults of the format: all true.
    let (mut dummy_prefix, mut remove_spaces, mut escape_spaces) = (true, true, true);
    for (field, value) in fields(model)? {
        let Value::Bytes(message) = value else { continue };
        match field {
            1 => {
                let mut p = Piece { text: String::new(), score: 0.0, kind: 1 };
                for f in fields(message)? {
                    match f {
                        (1, Value::Bytes(t)) => p.text = String::from_utf8(t.to_vec()).map_err(|e| e.to_string())?,
                        (2, Value::Bytes(&[a, b, c, d])) => p.score = f32::from_le_bytes([a, b, c, d]),
                        (3, Value::Number(kind)) => p.kind = kind as u8,
                        _ => {}
                    }
                }
                pieces.push(p);
            }
            2 => {
                for f in fields(message)? {
                    match f {
                        (3, Value::Number(n)) => unigram = n == 1,
                        (35, Value::Number(n)) => byte_fallback = n != 0,
                        _ => {}
                    }
                }
            }
            3 => {
                for f in fields(message)? {
                    match f {
                        (2, Value::Bytes(map)) if !map.is_empty() => {
                            return Err("a tokenizer with a normalisation table".into());
                        }
                        (3, Value::Number(n)) => dummy_prefix = n != 0,
                        (4, Value::Number(n)) => remove_spaces = n != 0,
                        (5, Value::Number(n)) => escape_spaces = n != 0,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if !unigram || !byte_fallback || dummy_prefix || remove_spaces || !escape_spaces {
        return Err("a tokenizer with other settings than those that ime-lm implements".into());
    }
    Ok(pieces)
}
