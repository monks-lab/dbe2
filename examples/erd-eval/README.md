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

## Results (11.0.1)

F1 counts columns placed in the right table. "Before" is the engine without this release's schema rules.

| Dataset | Before | Rules only | Rules and model | What still differs |
| --- | --- | --- | --- | --- |
| hospital | 0.25 | 0.76 | 1.00 | |
| beers | 0.85 | 1.00 | 1.00 | |
| flights | 0.67 | 0.75 | 0.75 | Actual departure and arrival times stay with each report |
| movies_1 | 0.55 | 1.00 | 1.00 | |
| superstore | 0.29 | 0.86 | 0.86 | See below |
| rayyan | 0.78 | 0.80 | 0.80 | No `Journal` table |

The model answers came from Claude. "Before" for the last three was measured after the first round of improvements.

The remaining differences are not repaired on purpose:

- **flights**: the websites agree on scheduled times but not on actual ones. The most common actual departure time is
  the true one for only 36 of 100 flights, so choosing it would invent data.
- **superstore**: 32 product ids name two different products, so the name cannot belong to the id. Eleven orders have
  no postcode, so city and state stay with the order. The engine also found a rule the drawing lacks: the discount
  depends on state and sub-category, without exception in 9,994 rows.
- **rayyan**: journals have several ISSNs (print and online), and more than half of the abbreviations are missing.
