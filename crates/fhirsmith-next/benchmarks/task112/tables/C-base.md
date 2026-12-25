
### first use, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-now | js-405-catC | js-main-catC | rust-now vs js-405-catC | rust-now vs js-main-catC |
|---|---|---|---|---|---|---|---|
| OM01 | light | 94 | 0.30-0.34 | 2.02-2.21 | 1.45-2.04 | faster 6.66x | faster 5.48x |
| OM02 | light | 94 | 0.18-0.23 | 1.06-1.12 | 1.09-1.14 | faster 5.38x | faster 5.48x |
| UN01 | light | 100 | 0.30-0.37 | 46.7-59.1 | 53.1-59.6 | faster 156.65x | faster 166.94x |
| UN02 | light | 100 | 0.28-0.31 | 103-113 | 97.3-116 | faster 366.70x | faster 363.88x |

### repeat, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-now | js-405-catC | js-main-catC | rust-now vs js-405-catC | rust-now vs js-main-catC |
|---|---|---|---|---|---|---|---|
| OM01 | light | 94 | 0.30-0.37 | 1.89-1.93 | 1.43-1.86 | faster 5.68x | faster 4.91x |
| OM02 | light | 94 | 0.19-0.26 | 1.07-1.10 | 1.05-1.10 | faster 4.81x | faster 4.76x |
| UN01 | light | 100 | 0.35-0.39 | 52.6-60.2 | 53.5-57.0 | faster 153.94x | faster 150.83x |
| UN02 | light | 100 | 0.26-0.30 | 93.2-118 | 108-111 | faster 376.93x | faster 390.52x |

### first use, 8 clients (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-now | js-405-catC | js-main-catC | rust-now vs js-405-catC | rust-now vs js-main-catC |
|---|---|---|---|---|---|---|---|
| OM01 | light | 94 | 1.05-1.09 | 6.58-6.71 | 6.58-6.65 | faster 6.20x | faster 6.17x |
| OM02 | light | 94 | 0.72-1.00 | 4.80-4.86 | 4.81-4.89 | faster 5.63x | faster 5.65x |
| UN01 | light | 100 | 0.96-1.04 | 89.8-91.9 | 90.4-91.9 | faster 90.69x | faster 90.98x |
| UN02 | light | 100 | 0.79-0.97 | 181-183 | 183-185 | faster 206.23x | faster 209.00x |

### starts

| server | startup s | resident MiB at start (anonymous / file) | peak MiB |
|---|---|---|---|
| rust-now | 2.1-2.5 | 770-772 (760-761 / 10) | 857-869 |
<!-- load before: ['2.43', '2.73', '2.59'] -->
| js-405-catC | 5.1-6.1 | 655-755 (581-681 / 73) | 702-808 |
<!-- load before: ['2.78', '2.79', '2.37'] -->
| js-main-catC | 5.1-6.1 | 653-756 (580-683 / 73) | 701-808 |
<!-- load before: ['2.18', '3.30', '2.27'] -->
