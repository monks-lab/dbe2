# ERDs compared with hand-made ones

`designs.json` holds ER diagrams drawn by hand for six public, messy datasets. `erd_eval` runs the engine on the dirty
files, compares its tables with the drawing, and, where the true values are known, counts the cells that the repairs
got right and wrong.

The designs for `hospital`, `beers` and `flights` were written before the engine saw the files, and the engine was then
improved on them. `superstore`, `rayyan` and `movies_1` were added later as unseen files. Two of their designs were
corrected after the first run, because the drawing had missed something in the file: the two extra sheets under the
Superstore orders, and the author lists.

## Data

The files are not part of this repository. Put them in one folder:

| File | Source |
| --- | --- |
| `hospital`, `beers`, `flights`, `rayyan`, `movies_1` (`-dirty.csv`, `-clean.csv`) | `datasets/<name>/dirty.csv` and `clean.csv` of [BigDaMa/raha](https://github.com/BigDaMa/raha) |
| `superstore-dirty.csv` | `data/superstore.csv` of [leonism/sample-superstore](https://github.com/leonism/sample-superstore) |

## Run

```
cargo run --release -p dbe2-core --example erd_eval -- <folder> [answers folder]
```

`ERD_EVAL_VERBOSE=1` lists every repair. `ERD_EVAL_DESIGNS=<file>` compares with other
designs, in the format of `designs.json`. With an answers folder, the question for the language model is written to
`<name>.prompt.txt`. Save the model's answer as `<name>.json` and run again.

To let a downloaded model clean the files first (desktop only), point `DBE2_AI` at the app's `ai` folder:

```
cargo run --release -p dbe2 --example agent_eval -- <folder> <answers folder> '{"aiGpu":"cuda"}'
```

## Results (after 12.0.0)

F1 counts columns placed in the right table. "Before" is the engine without the schema rules of version 11. The two
Qwen3.5 columns are one run each of the cleaning agent, together with the decision model vLLM D3 Lite, on CUDA. The Claude
column was measured with version 11's review and not repeated. With the 4B model, only `superstore` and `rayyan` were
measured again after 12.0.0.

| Dataset | Before | Algorithms only | Qwen3.5 2B | Qwen3.5 4B | Claude | What still differs |
| --- | --- | --- | --- | --- | --- | --- |
| hospital | 0.25 | 0.76 | 0.76 | 0.96 | 1.00 | |
| beers | 0.85 | 1.00 | 1.00 | 1.00 | 1.00 | |
| flights | 0.67 | 0.75 | 0.75 | 0.75 | 0.75 | Actual departure and arrival times stay with each report |
| movies_1 | 0.55 | 1.00 | 1.00 | 1.00 | 1.00 | |
| superstore | 0.29 | 0.87 | 0.87 | 0.85 | 0.86 | See below |
| rayyan | 0.78 | 0.92 | 0.92 | 0.92 | 0.80 | The ISSN is not in `Journal` |

"Before" for the last three was measured after the first round of improvements.

The remaining differences are not repaired on purpose:

- **flights**: the websites agree on scheduled times but not on actual ones. The most common actual departure time is
  the true one for only 36 of 100 flights, so choosing it would invent data.
- **superstore**: 32 product ids name two different products, so the name cannot belong to the id. Six orders (11 rows)
  have no postcode; their city and state are kept in a small table of exceptions. The engine also found a rule the
  drawing lacks: the discount depends on state and sub-category, without exception in 9,994 rows. The 4B model left a
  contradicting city for one postcode, so the city stayed with the order.
- **rayyan**: 14 journals have several ISSNs (print and online), so the ISSN stays with the article.
