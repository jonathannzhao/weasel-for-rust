# The model file

`ime-lm` reads one file with weights and tokenizer. It is not in this repository. This page says what it is made from,
how, and how it was checked.

## Source

`Voltline/vimeml-tiny-zh-v1` on Hugging Face, revision `4786b99ab42d2dfdc61d124927107e41c06f3cc0`: 20,036,736
parameters, vocabulary 12,288, context 128 tokens, width 384, 9 layers, 6 heads, SwiGLU 960, one matrix for token
embedding and output layer. Only two of its files are used:

| File | SHA-256 |
| --- | --- |
| `inference/weights.pt` | `863631c77cb4a2421a79689988cfe490ecc5475678a92c943976820d46a3792a` |
| `inference/tokenizer.model` | `68bd37c45bcb018b32b2eef5b241561ab5b6dc1b77c1c3aadcc1b41c4bf47e5a` |

Licence: GPL-3.0-or-later with an additional permission for application stores (`LICENSE-EXCEPTION` there). Quantised
or converted weights count as object code; their source is the published weights together with `tools/lm-convert`. A
program that ships the file must offer that source, and show the licence and the attribution of the training data in
the `NOTICE.md` of the model: FineWeb2 `cmn_Hani` (ODC-By 1.0, Common Crawl terms of use) and LCCC-base (MIT; its
authors add that it is meant for research).

## Conversion

    cd tools/lm-convert
    cargo run --release -- <folder with the two files> <new file>            # int8, for use
    cargo run --release -- <folder with the two files> <new file> --f32      # exact, for comparisons only

The tool refuses files with other hashes. It needs neither Python nor PyTorch nor any other data: how large the inputs
of each matrix are is measured on 1536 texts that the model writes itself (`src/quantize.rs`), always the same ones.
About one minute. Results on a computer with AVX2 and FMA, Linux:

| File | Bytes | SHA-256 |
| --- | --- | --- |
| int8 | 30,416,384 | `fd7ce53a13db572a52598e96ca684bd42ffeed0ca31d9fa8cd6d56ecdc977117` |
| f32 | 80,493,696 | `c2a2c1b10480bb044e197a5106546ddef34ddadbd528d37650d1f55d62714f5f` |

The file has a version number, its length and a checksum (XXH64); `Model::open` checks all three. The scripts of this
repository look for `vimeml-int8-2.ime` in the folder `models`.

## Numbers

int8 weights with one scale for each output; inputs with 256 steps for each token; products are exact integers. The
token embedding is stored a second time as i16, because its rounding showed and only the rows in use are ever read.

Compared with the published Python code (PyTorch 2.16, sentencepiece 0.2.1), 2026-12-23:

* Tokenizer: 111,500 texts (web, chat, cut anywhere, random Unicode, control characters), 3,812,990 tokens, all equal.
* f32, logits of 31 sequences of 1 to 128 tokens (14.9 million numbers): largest difference 0.00006. Scores of 8,334
  groups with 93,815 candidates: largest difference 0.00006, always the same first candidate.
* int8, 2,940 groups of 10 conversions of the same syllables that were used for nothing else: score of a candidate off
  by 0.084 on average, 0.77 at most; the same first candidate in 99.29 %. The candidate that stood in the text comes
  first in 2,092 of 2,448 groups, with the exact weights in 2,099.
* AVX-VNNI, AVX2 and plain Rust multiply int8 matrices to the same bits. The Windows program under Wine gives the same
  numbers as the Linux program.

At most 64 tokens of the text before the cursor are read (`Scorer::CONTEXT_TOKENS`), of longer texts the end. After
texts of 150 to 500 characters the right candidate comes first in 5,195 of 6,000 groups; with up to 96 tokens in 5,208.

## Repeating the checks

The scripts for the reference answers are Python and not in this repository, nor are the texts: test parts of FineWeb2
`cmn_Hani`, LCCC-base and CrossWOZ, and the dictionaries of rime-ice. The files that they wrote:

| File | Made by | SHA-256 |
| --- | --- | --- |
| `sentences.bin` | `make_data.py` | `577ecf6d6bc0f82bb58bb715fe88792ee41f662e50aeed42eee1ba620337ab0b` |
| `logits.bin`, `groups.bin` | `make_ref.py` | `3fb6f2ec9387e242...`, `eeed8357aef61100...` |
| `second.bin` (the untouched groups) | `second.py` | `d4a8d532a3dd62d317ca271fb70ad2db627e93f42cbd3f922267f69224dc5aa2` |
| `long.bin` (long texts, no scores) | `long.py` | `eb8eecdf8ee4f30e15f7ddc474f9e3c4a2e5e1d3fe94b66e9f91166d0ed78a88` |
| `bench.bin`, `typing.bin` | `bench_data.py`, `typing_bin.py` | `beef9aa560ffafe1...`, `36ffb599603c2587...` |

With M for the folder of the models:

    cargo run --release -p ime-lm --example verify -- tokens $M/vimeml-f32.ime $M/ref/sentences.bin
    cargo run --release -p ime-lm --example verify -- logits $M/vimeml-f32.ime $M/ref/logits.bin
    cargo run --release -p ime-lm --example verify -- scores $M/vimeml-int8-2.ime $M/ref/second.bin
    cargo run --release -p ime-lm --example verify -- same   $M/vimeml-f32.ime $M/ref/groups.bin
    cargo run --release -p ime-lm --example bench  -- $M/vimeml-int8-2.ime $M/ref/bench.bin $M/ref/typing.bin 1 2

`WLM_ISA=plain`, `avx2` or `avxvnni` chooses the instructions.
