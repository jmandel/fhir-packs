
### first use, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix | rust-now | rust-fix vs rust-now |
|---|---|---|---|---|---|
| OM01 | light | 94 | 0.33-0.40 | 0.33-0.38 | tie |
| OM02 | light | 94 | 0.18-0.20 | 0.18-0.19 | tie |
| UN01 | light | 100 | 0.28-0.33 | 0.25-0.34 | tie |
| UN02 | light | 100 | 0.23-0.32 | 0.27-0.31 | tie |

### repeat, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix | rust-now | rust-fix vs rust-now |
|---|---|---|---|---|---|
| OM01 | light | 94 | 0.37-0.47 | 0.39-0.43 | tie |
| OM02 | light | 94 | 0.19-0.29 | 0.18-0.21 | tie |
| UN01 | light | 100 | 0.35-0.41 | 0.29-0.38 | tie |
| UN02 | light | 100 | 0.24-0.28 | 0.29-0.35 | faster 1.22x |

### first use, 8 clients (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix | rust-now | rust-fix vs rust-now |
|---|---|---|---|---|---|
| OM01 | light | 94 | 0.84-1.15 | 0.90-1.12 | tie |
| OM02 | light | 94 | 0.78-0.86 | 0.76-0.83 | tie |
| UN01 | light | 100 | 0.88-1.11 | 1.00-1.21 | tie |
| UN02 | light | 100 | 0.71-0.84 | 0.73-0.85 | tie |

### starts

| server | startup s | resident MiB at start (anonymous / file) | peak MiB |
|---|---|---|---|
| rust-fix | 1.14-1.19 | 770-773 (759-761 / 11) | 857-863 |
<!-- load before: ['2.62', '2.40', '1.79'] -->
| rust-now | 2.06-2.13 | 770-772 (760-762 / 10) | 859-867 |
<!-- load before: ['2.85', '2.19', '1.92'] -->
