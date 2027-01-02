## Tables — `std.data`

`std.data` works with tables whose columns have types and may have gaps, for reports and analyses that would otherwise need a database or a spreadsheet.

| Module | What it has |
| --- | --- |
| `std.data.column` | one column: `IntCol`, `FloatCol`, `BoolCol`, `StrCol`, each with its missing entries |
| `std.data.frame` | `Frame`, a table in memory: filter, sort, join, group |
| `std.data.expr` | the conditions and calculations in a filter; a comparison with a missing value is neither true nor false |
| `std.data.plan` | `LazyFrame`: collects the steps, simplifies them, and runs them at `collect()` |
| `std.data.io` | reads and writes CSV and Excel files |

`scan_csv` starts a lazy plan on a file. The rows are parsed and worked on only at `collect()`:

```super
use std.data.io.{scan_csv, write_xlsx}
use std.data.frame.{agg_sum}
use std.sys.fs.{fs_write_str}

+main() {
    fs_write_str("events.csv", "id,region,amount\n1,eu,10\n2,us,5\n3,eu,0\n4,us,7\n") or err { panic "{err}" }

    events = scan_csv("events.csv") or err { panic "{err}" }
    totals = events
        .where("amount > 0")
        .group_by(["region"], [agg_sum("amount", "total")])
        .collect() or err { panic "{err}" }
    print(totals.to_text(10))
    write_xlsx("totals.xlsx", totals, "Totals") or err { panic "{err}" }
}
```

```text
$ super run totals.sr
region | total
eu     | 10
us     | 12
```

The laws beside these modules say, among other things, that simplifying a plan does not change its result. `super verify` checks them (Part VI explains what such a check is worth).
