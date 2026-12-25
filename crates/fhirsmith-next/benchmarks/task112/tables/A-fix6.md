
### first use, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix | rust-now | rust-fix vs rust-now |
|---|---|---|---|---|---|
| LK01 | published | 100 | 0.37-0.60 | 0.49-0.58 | tie |
| LK02 | published | 100 | 0.57-0.62 | 0.48-0.50 | slower 1.21x |
| LK03 | published | 100 | 0.24-0.26 | 0.23-0.27 | tie |
| LK04 | published | 100 | 0.43-0.48 | 0.40-0.42 | slower 1.10x |
| LK05 | published | 100 | 0.22-0.26 | 0.20-0.25 | tie |
| VC01 | published | 100 | 0.38-0.40 | 0.38-0.41 | tie |
| VC02 | published | 100 | 0.30-0.43 | 0.41-0.45 | tie |
| VC03 | published | 100 | 0.40-0.45 | 0.48-0.51 | faster 1.16x |
| SS01 | published | 100 | 0.22-0.25 | 0.18-0.20 | slower 1.24x |
| CM01 | published | 98 | 0.20-0.27 (differs 98) | 0.19-0.29 (differs 98) | tie |
| CM02 | published | 85 | 0.26-0.28 (differs 85) | 0.26-0.28 (differs 85) | tie |
| FS01 | published | 88 | 0.31-0.35 (differs 3) | 6.48-6.72 (differs 3) | faster 19.81x |
| EX01 | published | 100 | 3.07-3.46 (differs 82) | 2.80-3.21 (differs 82) | tie |
| EX02 | published | 100 | 0.63-0.73 (differs 46) | 0.58-0.74 (differs 46) | tie |
| EX03 | published | 100 | 3.04-3.29 | 3.12-3.17 | tie |
| EX04 | published | 58 | 18.1-22.6 | 18.5-23.3 | tie |
| EX05 | published | 99 | 0.74-0.95 (differs 9) | 0.82-0.84 (differs 9) | tie |
| EX06 | published | 19 | 1.12-1.19 (differs 18) | 1.08-1.16 (differs 18) | tie |
| EX07 | published | 100 | 4.70-5.67 (differs 43) | 5.08-5.83 (differs 43) | tie |
| EX08 | published | 100 | 1.71-1.79 | 1.44-1.81 | tie |
| LK01 | generated | 100 | 0.51-0.62 | 0.44-0.57 | tie |
| LK02 | generated | 100 | 0.43-0.49 | 0.44-0.50 | tie |
| LK03 | generated | 100 | 0.23-0.25 | 0.24-0.26 | tie |
| LK04 | generated | 100 | 0.37-0.40 | 0.31-0.40 | tie |
| LK05 | generated | 100 | 0.21-0.26 | 0.18-0.24 | tie |
| VC01 | generated | 100 | 0.36-0.39 | 0.38-0.42 | tie |
| VC02 | generated | 100 | 0.37-0.40 | 0.36-0.40 | tie |
| VC03 | generated | 87 | 0.40-0.44 | 0.51-0.54 | faster 1.25x |
| SS01 | generated | 100 | 0.20-0.24 | 0.24-0.24 | tie |
| CM01 | generated | 100 | 0.24-0.26 (differs 100) | 0.21-0.27 (differs 100) | tie |
| CM02 | generated | 56 | 0.25-0.27 (differs 56) | 0.21-0.28 (differs 56) | tie |
| FS01 | generated | 100 | 0.39-0.41 (differs 8) | 6.64-6.89 (differs 8) | faster 16.95x |
| EX01 | generated | 100 | 1.11-1.13 (differs 28) | 1.08-1.18 (differs 28) | tie |
| EX02 | generated | 100 | 0.49-0.62 (differs 53) | 0.42-0.59 (differs 53) | tie |
| EX03 | generated | 100 | 0.95-1.04 | 0.84-1.18 | tie |
| EX04 | generated | 100 | 0.97-1.28 | 1.10-1.13 | tie |
| EX05 | generated | 100 | 0.56-0.66 (differs 6) | 0.57-0.62 (differs 6) | tie |
| EX06 | generated | 100 | 1.06-1.07 (differs 20) | 0.97-1.08 (differs 20) | tie |
| EX07 | generated | 98 | 1.43-1.52 (differs 31) | 1.46-1.81 (differs 31) | tie |
| EX08 | generated | 100 | 1.25-1.29 | 1.13-1.31 | tie |
| TR01 | new | 60 | 0.21-0.30 | 0.19-0.28 | tie |
| BV01 | new | 100 | 0.58-0.74 | 0.47-0.69 | tie |
| BV02 | new | 100 | 2.38-2.49 | 2.41-2.54 | tie |
| SR01 | new | 97 | 11.5-11.9 (differs 6) | 18.5-19.0 (differs 6) | faster 1.60x |
| SR02 | new | 100 | 40.8-41.5 (differs 100) | 58.1-59.0 (differs 100) | faster 1.42x |
| SR03 | new | 26 | 27.0-27.7 (differs 4) | 770-791 (differs 4) | faster 28.54x |
| MD01 | new | 20 | 0.27-0.29 (differs 20) | 0.28-0.30 (differs 20) | tie |
| MD02 | new | 20 | 12.2-13.4 (differs 20) | 8.17-11.6 (differs 20) | slower 1.29x |
| LP01 | new | 100 | 0.54-0.61 | 0.42-0.61 | tie |
| LP02 | new | 100 | 0.59-0.62 (differs 35) | 0.49-0.60 (differs 35) | tie |
| EE01 | new | 100 | 2.71-2.95 (differs 29) | 2.54-2.86 (differs 29) | tie |
| EE02 | new | 100 | 4.59-4.89 (differs 39) | 4.36-4.77 (differs 39) | tie |
| EE03 | new | 100 | 0.25-0.33 | 0.47-0.53 | faster 1.73x |
| VR01 | new | 100 | 0.45-0.48 | 6.67-6.91 | faster 14.55x |

### repeat, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix | rust-now | rust-fix vs rust-now |
|---|---|---|---|---|---|
| LK01 | published | 100 | 0.38-0.60 | 0.54-0.60 | tie |
| LK02 | published | 100 | 0.72-0.78 | 0.62-0.75 | tie |
| LK03 | published | 100 | 0.29-0.31 | 0.26-0.30 | tie |
| LK04 | published | 100 | 0.42-0.46 | 0.38-0.44 | tie |
| LK05 | published | 100 | 0.22-0.26 | 0.20-0.26 | tie |
| VC01 | published | 100 | 0.39-0.42 | 0.43-0.44 | faster 1.07x |
| VC02 | published | 100 | 0.32-0.46 | 0.41-0.45 | tie |
| VC03 | published | 100 | 0.43-0.46 | 0.53-0.57 | faster 1.24x |
| SS01 | published | 100 | 0.22-0.26 | 0.19-0.27 | tie |
| CM01 | published | 98 | 0.23-0.25 (differs 98) | 0.24-0.29 (differs 98) | tie |
| CM02 | published | 85 | 0.26-0.32 (differs 85) | 0.29-0.31 (differs 85) | tie |
| FS01 | published | 88 | 0.31-0.34 (differs 3) | 6.42-6.68 (differs 3) | faster 19.96x |
| EX01 | published | 100 | 2.74-3.55 (differs 82) | 3.07-3.85 (differs 82) | tie |
| EX02 | published | 100 | 0.71-0.74 (differs 46) | 0.71-0.73 (differs 46) | tie |
| EX03 | published | 100 | 2.99-3.35 | 2.68-3.33 | tie |
| EX04 | published | 58 | 16.2-22.0 | 15.3-22.1 | tie |
| EX05 | published | 99 | 0.81-1.00 (differs 9) | 0.95-1.03 (differs 9) | tie |
| EX06 | published | 19 | 1.11-1.15 (differs 18) | 1.17-1.23 (differs 18) | faster 1.06x |
| EX07 | published | 100 | 5.02-5.57 (differs 43) | 4.38-5.60 (differs 43) | tie |
| EX08 | published | 100 | 1.77-2.14 | 1.75-1.79 | tie |
| LK01 | generated | 100 | 0.60-0.64 | 0.48-0.64 | tie |
| LK02 | generated | 100 | 0.42-0.47 | 0.43-0.49 | tie |
| LK03 | generated | 100 | 0.26-0.30 | 0.27-0.31 | tie |
| LK04 | generated | 100 | 0.41-0.45 | 0.39-0.45 | tie |
| LK05 | generated | 100 | 0.22-0.25 | 0.20-0.28 | tie |
| VC01 | generated | 100 | 0.36-0.40 | 0.41-0.45 | faster 1.13x |
| VC02 | generated | 100 | 0.40-0.46 | 0.39-0.46 | tie |
| VC03 | generated | 87 | 0.43-0.45 | 0.52-0.53 | faster 1.20x |
| SS01 | generated | 100 | 0.24-0.28 | 0.24-0.27 | tie |
| CM01 | generated | 100 | 0.19-0.27 (differs 100) | 0.27-0.35 (differs 100) | faster 1.35x |
| CM02 | generated | 56 | 0.25-0.30 (differs 56) | 0.24-0.32 (differs 56) | tie |
| FS01 | generated | 100 | 0.38-0.41 (differs 8) | 6.47-6.79 (differs 8) | faster 16.98x |
| EX01 | generated | 100 | 0.91-1.17 (differs 28) | 1.25-1.36 (differs 28) | faster 1.26x |
| EX02 | generated | 100 | 0.59-0.62 (differs 53) | 0.56-0.60 (differs 53) | tie |
| EX03 | generated | 100 | 0.85-0.91 | 0.88-1.04 | tie |
| EX04 | generated | 100 | 0.83-1.14 | 1.12-1.22 | tie |
| EX05 | generated | 100 | 0.55-0.66 (differs 6) | 0.55-0.63 (differs 6) | tie |
| EX06 | generated | 100 | 0.98-1.06 (differs 20) | 0.94-1.06 (differs 20) | tie |
| EX07 | generated | 98 | 1.52-1.78 (differs 31) | 1.51-1.54 (differs 31) | tie |
| EX08 | generated | 100 | 1.40-1.50 | 1.34-1.50 | tie |
| TR01 | new | 60 | 0.26-0.30 | 0.19-0.33 | tie |
| BV01 | new | 100 | 0.73-0.76 | 0.77-0.79 | faster 1.05x |
| BV02 | new | 100 | 2.42-2.52 | 2.50-2.59 | tie |
| SR01 | new | 97 | 10.0-12.2 (differs 6) | 18.3-19.0 (differs 6) | faster 1.68x |
| SR02 | new | 100 | 40.8-41.8 (differs 100) | 58.8-59.4 (differs 100) | faster 1.43x |
| SR03 | new | 26 | 25.8-26.8 (differs 4) | 788-793 (differs 4) | faster 30.05x |
| MD01 | new | 20 | 0.25-0.28 (differs 20) | 0.27-0.38 (differs 20) | tie |
| MD02 | new | 20 | 12.2-14.2 (differs 20) | 8.35-13.5 (differs 20) | tie |
| LP01 | new | 100 | 0.50-0.61 | 0.51-0.60 | tie |
| LP02 | new | 100 | 0.57-0.60 (differs 35) | 0.58-0.60 (differs 35) | tie |
| EE01 | new | 100 | 2.62-2.88 (differs 29) | 2.78-2.82 (differs 29) | tie |
| EE02 | new | 100 | 4.89-5.10 (differs 39) | 4.42-5.18 (differs 39) | tie |
| EE03 | new | 100 | 0.36-0.41 | 0.71-0.72 | faster 1.86x |
| VR01 | new | 100 | 0.39-0.46 | 6.68-6.94 | faster 16.00x |

### first use, 8 clients (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix | rust-now | rust-fix vs rust-now |
|---|---|---|---|---|---|
| LK01 | published | 100 | 1.16-1.24 | 1.20-1.27 | tie |
| LK02 | published | 100 | 1.51-1.74 | 1.67-1.76 | tie |
| LK03 | published | 100 | 0.78-0.91 | 0.82-0.86 | tie |
| LK04 | published | 100 | 1.05-1.10 | 1.02-1.57 | tie |
| LK05 | published | 100 | 0.67-0.82 | 0.72-0.78 | tie |
| VC01 | published | 100 | 0.87-0.95 | 0.88-0.90 | tie |
| VC02 | published | 100 | 0.89-0.98 | 0.91-1.03 | tie |
| VC03 | published | 99 | 0.97-1.00 | 1.11-1.45 | faster 1.30x |
| SS01 | published | 100 | 0.74-0.85 | 0.62-0.80 | tie |
| CM01 | published | 96 | 0.72-0.79 (differs 96) | 0.69-0.81 (differs 96) | tie |
| CM02 | published | 85 | 0.81-0.93 (differs 85) | 0.83-0.87 (differs 85) | tie |
| FS01 | published | 92 | 1.03-1.17 (differs 6) | 7.56-7.87 (differs 6) | faster 7.00x |
| EX01 | published | 100 | 8.23-8.87 (differs 87) | 7.39-9.10 (differs 87) | tie |
| EX02 | published | 99 | 1.64-1.99 (differs 49) | 1.65-1.69 (differs 49) | tie |
| EX03 | published | 100 | 6.37-6.63 | 6.18-6.67 | tie |
| EX04 | published | 57 | 37.9-42.9 | 47.6-48.2 | faster 1.19x |
| EX05 | published | 100 | 1.99-2.33 (differs 4) | 2.17-2.65 (differs 4) | tie |
| EX06 | published | 19 | 3.46-4.14 (differs 18) | 3.73-6.38 (differs 18) | tie |
| EX07 | published | 100 | 10.6-11.1 (differs 44) | 10.9-11.7 (differs 44) | tie |
| EX08 | published | 100 | 3.17-4.00 | 3.86-4.24 | tie |
| LK01 | generated | 100 | 1.37-1.51 | 1.31-1.64 | tie |
| LK02 | generated | 100 | 1.23-1.34 | 1.23-1.25 | tie |
| LK03 | generated | 100 | 0.76-0.89 | 0.82-0.95 | tie |
| LK04 | generated | 100 | 0.95-1.08 | 0.92-1.12 | tie |
| LK05 | generated | 100 | 0.58-0.77 | 0.64-0.86 | tie |
| VC01 | generated | 100 | 0.89-0.98 | 0.87-0.98 | tie |
| VC02 | generated | 100 | 0.95-0.97 | 0.87-0.96 | tie |
| VC03 | generated | 73 | 1.00-1.11 | 0.98-1.41 | tie |
| SS01 | generated | 100 | 0.71-0.79 | 0.62-0.78 | tie |
| CM01 | generated | 100 | 0.78-0.82 (differs 100) | 0.67-0.89 (differs 100) | tie |
| CM02 | generated | 56 | 0.65-1.00 (differs 56) | 0.77-0.85 (differs 56) | tie |
| FS01 | generated | 100 | 1.02-1.21 (differs 4) | 8.86-9.27 (differs 4) | faster 8.13x |
| EX01 | generated | 100 | 3.50-4.11 (differs 33) | 4.54-5.32 (differs 33) | faster 1.29x |
| EX02 | generated | 100 | 1.73-1.86 (differs 39) | 1.76-2.23 (differs 39) | tie |
| EX03 | generated | 100 | 2.25-3.15 | 2.42-2.81 | tie |
| EX04 | generated | 97 | 2.25-2.92 | 2.76-3.10 | tie |
| EX05 | generated | 100 | 1.42-1.63 (differs 8) | 1.57-1.58 (differs 8) | tie |
| EX06 | generated | 100 | 3.46-4.31 (differs 23) | 3.74-4.57 (differs 23) | tie |
| EX07 | generated | 98 | 9.38-11.6 (differs 37) | 10.4-11.0 (differs 37) | tie |
| EX08 | generated | 100 | 3.24-3.61 | 3.74-3.87 | faster 1.11x |
| TR01 | new | 49 | 0.82-1.07 | 0.62-0.85 | tie |
| BV01 | new | 100 | 1.69-1.82 | 1.76-1.83 | tie |
| BV02 | new | 100 | 4.94-5.53 | 5.70-6.21 | faster 1.14x |
| SR01 | new | 97 | 14.0-16.9 (differs 4) | 26.7-31.2 (differs 4) | faster 1.88x |
| SR02 | new | 100 | 78.7-85.6 (differs 100) | 102-104 (differs 100) | faster 1.26x |
| SR03 | new | 97 | 65.2-67.8 (differs 12) | 1606-1616 (differs 12) | faster 24.22x |
| MD01 | new | 20 | 1.31-1.52 (differs 20) | 1.15-1.22 (differs 20) | slower 1.20x |
| MD02 | new | 20 | 49.2-54.1 (differs 20) | 45.8-52.6 (differs 20) | tie |
| LP01 | new | 100 | 1.28-1.42 | 1.42-1.43 | faster 1.06x |
| LP02 | new | 100 | 1.56-1.72 (differs 32) | 1.47-1.70 (differs 32) | tie |
| EE01 | new | 100 | 4.78-5.89 (differs 43) | 5.45-5.57 (differs 43) | tie |
| EE02 | new | 100 | 7.70-8.65 (differs 40) | 8.11-8.99 (differs 40) | tie |
| EE03 | new | 100 | 1.02-1.04 | 1.44-1.62 | faster 1.48x |
| VR01 | new | 100 | 1.80-1.90 | 10.7-11.5 | faster 6.01x |

### starts

| server | startup s | resident MiB at start (anonymous / file) | peak MiB |
|---|---|---|---|
| rust-fix | 3.76-3.88 | 1082-1097 (1070-1085 / 12) | 4583-4948 |
<!-- load before: ['3.04', '2.18', '3.60'] -->
| rust-now | 10.16-10.29 | 2073-2074 (2062 / 11) | 5255-5346 |
<!-- load before: ['2.52', '3.25', '3.63'] -->
