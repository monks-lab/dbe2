# Demonstration data

These files are the small datasets of the ICDE 2027 demonstration.
Load them with **Add files** in the Menu (desktop) or on the *Data* screen (Android).

| File | Rows | Used for |
|---|---|---|
| `demo-orders.csv` | 245 | The request *"normalize to 3NF, check lossless join and dependency preservation, draw an ER diagram and generate SQL for PostgreSQL"*. DBE<sub>2</sub> mines 39 FDs and yields five relations in 3NF: order lines, orders, customers, products and cities. |
| `messy-orders.csv` | 247 | Messy data. The same orders with typos, gaps, mixed date and price formats, a wrong city and two repeated rows. Cleaning recovers the same five relations; with *Repair typos, gaps and mixed formats* off, products and cities are not separated. |
| `enrollment.csv` | 120 | One changed step. Each teacher teaches one course, and a student and a course determine the teacher. 3NF keeps the table whole. BCNF splits it losslessly but loses `student_id, course → teacher`. |
| `courses.csv` | 31 | Fourth normal form. A course's teachers and its books are independent lists, so the 4NF step finds `course ->> teacher` and splits the table in two. |

The large multi-file inputs of the scalability scenario are generated, not stored here:

```bash
cargo run --release -p dbe2-core --example demo_data -- <dir>
```

This writes nine related retail tables (431,991 rows, 891 columns). See [`docs/EVALUATION.md`](../../docs/EVALUATION.md) for the measurements.
