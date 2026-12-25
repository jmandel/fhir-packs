
### first use, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix-vsac | rust-now-vsac | rust-fix-vsac vs rust-now-vsac |
|---|---|---|---|---|---|
| LK01 | published | 100 | 0.45-0.57 | 0.52-0.58 | tie |
| LK02 | published | 100 | 0.49-0.58 | 0.50-0.54 | tie |
| LK03 | published | 100 | 0.20-0.27 | 0.20-0.25 | tie |
| LK04 | published | 100 | 0.40-0.45 | 0.45-0.47 | tie |
| LK05 | published | 100 | 0.21-0.23 | 0.23-0.23 | tie |
| VC01 | published | 100 | 0.29-0.40 | 0.32-0.38 | tie |
| VC02 | published | 100 | 0.41-0.44 | 0.34-0.42 | tie |
| VC03 | published | 100 | 0.41-0.46 | 0.50-0.52 | faster 1.18x |
| SS01 | published | 100 | 0.21-0.22 | 0.20-0.23 | tie |
| CM01 | published | 98 | 0.23-0.28 (differs 98) | 0.21-0.26 (differs 98) | tie |
| CM02 | published | 85 | 0.25-0.26 (differs 85) | 0.23-0.25 (differs 85) | tie |
| FS01 | published | 88 | 0.40-0.43 (differs 39) | 11.9-13.0 (differs 39) | faster 29.86x |
| EX01 | published | 100 | 3.32-3.60 (differs 82) | 2.99-3.04 (differs 82) | slower 1.15x |
| EX02 | published | 100 | 0.67-0.70 (differs 46) | 0.57-0.73 (differs 46) | tie |
| EX03 | published | 100 | 3.06-3.27 | 2.77-3.15 | tie |
| EX04 | published | 58 | 14.8-21.3 | 18.4-22.7 | tie |
| EX05 | published | 99 | 0.82-0.92 (differs 9) | 0.74-0.89 (differs 9) | tie |
| EX06 | published | 19 | 0.74-1.20 (differs 18) | 0.68-1.17 (differs 18) | tie |
| EX07 | published | 100 | 5.05-5.45 (differs 43) | 4.61-5.52 (differs 43) | tie |
| EX08 | published | 100 | 1.50-1.65 | 1.57-1.75 | tie |
| LK01 | generated | 100 | 0.44-0.51 | 0.45-0.57 | tie |
| LK02 | generated | 100 | 0.38-0.45 | 0.43-0.48 | tie |
| LK03 | generated | 100 | 0.23-0.25 | 0.24-0.26 | tie |
| LK04 | generated | 100 | 0.38-0.39 | 0.38-0.40 | tie |
| LK05 | generated | 100 | 0.22-0.23 | 0.21-0.25 | tie |
| VC01 | generated | 100 | 0.35-0.39 | 0.36-0.38 | tie |
| VC02 | generated | 100 | 0.38-0.42 | 0.36-0.40 | tie |
| VC03 | generated | 87 | 0.44-0.45 | 0.52-0.52 | faster 1.17x |
| SS01 | generated | 100 | 0.20-0.24 | 0.19-0.24 | tie |
| CM01 | generated | 100 | 0.23-0.25 (differs 100) | 0.24-0.27 (differs 100) | tie |
| CM02 | generated | 56 | 0.24-0.28 (differs 56) | 0.26-0.29 (differs 56) | tie |
| FS01 | generated | 100 | 0.52-0.56 (differs 67) | 13.0-13.3 (differs 67) | faster 24.56x |
| EX01 | generated | 100 | 0.93-1.11 (differs 28) | 1.26-1.38 (differs 28) | faster 1.29x |
| EX02 | generated | 100 | 0.54-0.64 (differs 53) | 0.56-0.62 (differs 53) | tie |
| EX03 | generated | 100 | 0.89-0.96 | 0.87-0.93 | tie |
| EX04 | generated | 100 | 1.10-1.20 | 1.08-1.20 | tie |
| EX05 | generated | 100 | 0.60-0.65 (differs 6) | 0.58-0.66 (differs 6) | tie |
| EX06 | generated | 100 | 0.90-1.08 (differs 20) | 0.90-1.07 (differs 20) | tie |
| EX07 | generated | 98 | 1.47-1.76 (differs 31) | 1.38-1.49 (differs 31) | tie |
| EX08 | generated | 100 | 1.13-1.25 | 1.15-1.35 | tie |
| TR01 | new | 60 | 0.21-0.22 | 0.21-0.23 | tie |
| BV01 | new | 100 | 0.72-0.74 | 0.51-0.73 | tie |
| BV02 | new | 100 | 2.41-2.53 | 2.39-2.51 | tie |
| SR01 | new | 97 | 19.4-20.4 (differs 67) | 26.8-30.5 (differs 67) | faster 1.44x |
| SR02 | new | 100 | 41.5-42.4 (differs 100) | 58.4-59.2 (differs 100) | faster 1.40x |
| SR03 | new | 19 | 40.2-41.4 (differs 14) | 1055-1072 (differs 14) | faster 26.06x |
| MD01 | new | 20 | 0.27-0.29 (differs 20) | 0.20-0.28 (differs 20) | tie |
| MD02 | new | 20 | 9.67-12.6 (differs 20) | 8.24-12.2 (differs 20) | tie |
| LP01 | new | 100 | 0.55-0.63 | 0.51-0.63 | tie |
| LP02 | new | 100 | 0.55-0.60 (differs 35) | 0.47-0.58 (differs 35) | tie |
| EE01 | new | 100 | 2.27-2.77 (differs 29) | 2.47-2.89 (differs 29) | tie |
| EE02 | new | 100 | 3.70-4.54 (differs 39) | 4.63-4.85 (differs 39) | faster 1.15x |
| EE03 | new | 100 | 0.25-0.36 | 0.53-0.62 | faster 1.91x |
| VR01 | new | 100 | 0.64-0.69 (differs 100) | 13.2-13.3 (differs 100) | faster 20.00x |

### repeat, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix-vsac | rust-now-vsac | rust-fix-vsac vs rust-now-vsac |
|---|---|---|---|---|---|
| LK01 | published | 100 | 0.47-0.57 | 0.46-0.61 | tie |
| LK02 | published | 100 | 0.55-0.68 | 0.68-0.78 | tie |
| LK03 | published | 100 | 0.23-0.32 | 0.29-0.32 | tie |
| LK04 | published | 100 | 0.42-0.44 | 0.45-0.46 | faster 1.05x |
| LK05 | published | 100 | 0.22-0.27 | 0.24-0.29 | tie |
| VC01 | published | 100 | 0.37-0.39 | 0.39-0.42 | faster 1.08x |
| VC02 | published | 100 | 0.43-0.46 | 0.42-0.45 | tie |
| VC03 | published | 100 | 0.47-0.49 | 0.54-0.54 | faster 1.13x |
| SS01 | published | 100 | 0.20-0.24 | 0.18-0.28 | tie |
| CM01 | published | 98 | 0.28-0.31 (differs 98) | 0.24-0.29 (differs 98) | tie |
| CM02 | published | 85 | 0.24-0.31 (differs 85) | 0.23-0.30 (differs 85) | tie |
| FS01 | published | 88 | 0.41-0.45 (differs 39) | 10.8-13.0 (differs 39) | faster 27.66x |
| EX01 | published | 100 | 3.11-3.37 (differs 82) | 3.24-3.76 (differs 82) | tie |
| EX02 | published | 100 | 0.72-0.72 (differs 46) | 0.69-0.73 (differs 46) | tie |
| EX03 | published | 100 | 2.89-3.19 | 2.71-3.05 | tie |
| EX04 | published | 58 | 14.2-22.4 | 21.1-22.8 | tie |
| EX05 | published | 99 | 0.95-1.00 (differs 9) | 0.91-1.02 (differs 9) | tie |
| EX06 | published | 19 | 1.08-1.21 (differs 18) | 1.18-1.24 (differs 18) | tie |
| EX07 | published | 100 | 4.95-5.31 (differs 43) | 5.18-5.38 (differs 43) | tie |
| EX08 | published | 100 | 1.82-2.13 | 1.94-2.09 | tie |
| LK01 | generated | 100 | 0.55-0.63 | 0.57-0.61 | tie |
| LK02 | generated | 100 | 0.42-0.48 | 0.40-0.48 | tie |
| LK03 | generated | 100 | 0.24-0.27 | 0.24-0.29 | tie |
| LK04 | generated | 100 | 0.43-0.45 | 0.39-0.43 | slower 1.08x |
| LK05 | generated | 100 | 0.21-0.24 | 0.21-0.26 | tie |
| VC01 | generated | 100 | 0.39-0.44 | 0.39-0.45 | tie |
| VC02 | generated | 100 | 0.41-0.44 | 0.35-0.43 | tie |
| VC03 | generated | 87 | 0.42-0.49 | 0.51-0.53 | faster 1.14x |
| SS01 | generated | 100 | 0.22-0.29 | 0.23-0.26 | tie |
| CM01 | generated | 100 | 0.26-0.28 (differs 100) | 0.27-0.31 (differs 100) | tie |
| CM02 | generated | 56 | 0.25-0.32 (differs 56) | 0.25-0.32 (differs 56) | tie |
| FS01 | generated | 100 | 0.51-0.52 (differs 67) | 12.9-13.2 (differs 67) | faster 25.46x |
| EX01 | generated | 100 | 0.93-1.15 (differs 28) | 1.30-1.48 (differs 28) | faster 1.33x |
| EX02 | generated | 100 | 0.58-0.61 (differs 53) | 0.58-0.62 (differs 53) | tie |
| EX03 | generated | 100 | 0.79-0.99 | 0.81-1.06 | tie |
| EX04 | generated | 100 | 1.13-1.19 | 1.11-1.20 | tie |
| EX05 | generated | 100 | 0.60-0.67 (differs 6) | 0.61-0.66 (differs 6) | tie |
| EX06 | generated | 100 | 0.93-1.04 (differs 20) | 0.94-1.01 (differs 20) | tie |
| EX07 | generated | 98 | 1.71-1.77 (differs 31) | 1.29-1.46 (differs 31) | slower 1.26x |
| EX08 | generated | 100 | 1.21-1.37 | 1.25-1.50 | tie |
| TR01 | new | 60 | 0.19-0.30 | 0.24-0.31 | tie |
| BV01 | new | 100 | 0.72-0.77 | 0.72-0.77 | tie |
| BV02 | new | 100 | 2.43-2.58 | 2.48-2.52 | tie |
| SR01 | new | 97 | 19.2-20.9 (differs 67) | 29.0-32.5 (differs 67) | faster 1.54x |
| SR02 | new | 100 | 41.6-42.3 (differs 100) | 58.2-59.3 (differs 100) | faster 1.40x |
| SR03 | new | 19 | 37.7-37.9 (differs 14) | 1059-1063 (differs 14) | faster 28.06x |
| MD01 | new | 20 | 0.26-0.29 (differs 20) | 0.20-0.28 (differs 20) | tie |
| MD02 | new | 20 | 9.75-15.6 (differs 20) | 11.2-14.2 (differs 20) | tie |
| LP01 | new | 100 | 0.52-0.63 | 0.54-0.59 | tie |
| LP02 | new | 100 | 0.56-0.59 (differs 35) | 0.57-0.59 (differs 35) | tie |
| EE01 | new | 100 | 2.66-2.81 (differs 29) | 2.63-2.83 (differs 29) | tie |
| EE02 | new | 100 | 4.10-5.07 (differs 39) | 4.90-4.95 (differs 39) | tie |
| EE03 | new | 100 | 0.31-0.42 | 0.67-0.70 | faster 1.88x |
| VR01 | new | 100 | 0.61-0.66 (differs 100) | 12.7-13.1 (differs 100) | faster 20.26x |

### first use, 8 clients (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-fix-vsac | rust-now-vsac | rust-fix-vsac vs rust-now-vsac |
|---|---|---|---|---|---|
| LK01 | published | 100 | 1.21-1.26 | 1.21-1.29 | tie |
| LK02 | published | 100 | 1.51-1.74 | 1.64-1.82 | tie |
| LK03 | published | 100 | 0.81-0.87 | 0.68-0.97 | tie |
| LK04 | published | 100 | 1.05-1.12 | 0.94-1.07 | tie |
| LK05 | published | 100 | 0.69-0.74 | 0.61-0.82 | tie |
| VC01 | published | 100 | 0.88-0.93 | 0.92-0.96 | tie |
| VC02 | published | 100 | 0.86-0.95 | 0.86-0.98 | tie |
| VC03 | published | 99 | 1.00-1.04 | 1.09-1.48 | faster 1.26x |
| SS01 | published | 100 | 0.60-0.70 | 0.71-0.79 | faster 1.16x |
| CM01 | published | 96 | 0.78-0.79 (differs 96) | 0.79-0.91 (differs 96) | tie |
| CM02 | published | 85 | 0.71-0.87 (differs 85) | 0.59-0.84 (differs 85) | tie |
| FS01 | published | 92 | 1.23-1.41 (differs 41) | 12.9-13.7 (differs 41) | faster 10.08x |
| EX01 | published | 100 | 7.35-8.60 (differs 87) | 8.48-8.84 (differs 87) | tie |
| EX02 | published | 99 | 1.63-1.86 (differs 49) | 1.71-1.83 (differs 49) | tie |
| EX03 | published | 100 | 6.26-6.92 | 5.64-6.25 | slower 1.11x |
| EX04 | published | 57 | 43.9-46.5 | 39.2-45.4 | tie |
| EX05 | published | 100 | 2.26-2.55 (differs 4) | 1.86-2.25 (differs 4) | slower 1.17x |
| EX06 | published | 19 | 3.97-4.71 (differs 18) | 3.37-5.26 (differs 18) | tie |
| EX07 | published | 100 | 10.5-11.6 (differs 44) | 10.5-11.3 (differs 44) | tie |
| EX08 | published | 100 | 3.63-4.09 | 3.80-4.45 | tie |
| LK01 | generated | 100 | 1.35-1.61 | 1.43-1.48 | tie |
| LK02 | generated | 100 | 1.12-1.25 | 1.20-1.26 | tie |
| LK03 | generated | 100 | 0.79-0.91 | 0.80-0.96 | tie |
| LK04 | generated | 100 | 0.94-0.99 | 0.98-1.04 | tie |
| LK05 | generated | 100 | 0.59-0.81 | 0.77-0.86 | tie |
| VC01 | generated | 100 | 0.85-0.94 | 0.90-0.96 | tie |
| VC02 | generated | 100 | 0.86-0.97 | 0.90-0.98 | tie |
| VC03 | generated | 73 | 0.94-0.99 | 1.07-1.26 | faster 1.20x |
| SS01 | generated | 100 | 0.56-0.77 | 0.60-0.77 | tie |
| CM01 | generated | 100 | 0.76-0.82 (differs 100) | 0.75-0.83 (differs 100) | tie |
| CM02 | generated | 56 | 0.62-0.72 (differs 56) | 0.74-0.93 (differs 56) | faster 1.24x |
| FS01 | generated | 100 | 1.22-1.32 (differs 71) | 16.4-17.2 (differs 71) | faster 13.20x |
| EX01 | generated | 100 | 4.26-5.26 (differs 33) | 4.76-5.17 (differs 33) | tie |
| EX02 | generated | 100 | 1.70-2.09 (differs 39) | 1.66-2.04 (differs 39) | tie |
| EX03 | generated | 100 | 2.22-2.94 | 2.16-2.76 | tie |
| EX04 | generated | 97 | 3.06-3.47 | 3.06-3.31 | tie |
| EX05 | generated | 100 | 1.57-1.78 (differs 8) | 1.45-1.60 (differs 8) | tie |
| EX06 | generated | 100 | 3.87-5.11 (differs 23) | 4.20-4.49 (differs 23) | tie |
| EX07 | generated | 98 | 10.1-12.7 (differs 37) | 9.39-11.6 (differs 37) | tie |
| EX08 | generated | 100 | 3.11-3.54 | 3.37-3.92 | tie |
| TR01 | new | 49 | 0.79-1.05 | 0.66-0.91 | tie |
| BV01 | new | 100 | 1.80-1.83 | 1.77-1.88 | tie |
| BV02 | new | 100 | 5.85-6.48 | 5.44-5.88 | tie |
| SR01 | new | 97 | 33.2-34.3 (differs 64) | 47.4-49.2 (differs 64) | faster 1.43x |
| SR02 | new | 100 | 83.9-95.7 (differs 100) | 94.8-117 (differs 100) | tie |
| SR03 | new | 74 | 79.0-86.1 (differs 52) | 1840-1999 (differs 52) | faster 23.26x |
| MD01 | new | 20 | 1.19-1.31 (differs 20) | 0.80-1.16 (differs 20) | slower 1.28x |
| MD02 | new | 20 | 49.8-60.3 (differs 20) | 50.8-58.0 (differs 20) | tie |
| LP01 | new | 100 | 1.37-1.50 | 1.32-1.42 | tie |
| LP02 | new | 100 | 1.44-1.64 (differs 32) | 1.54-1.63 (differs 32) | tie |
| EE01 | new | 100 | 4.82-5.55 (differs 43) | 5.49-5.91 (differs 43) | tie |
| EE02 | new | 100 | 8.45-10.00 (differs 40) | 8.09-8.40 (differs 40) | slower 1.12x |
| EE03 | new | 100 | 1.01-1.10 | 1.40-1.53 | faster 1.39x |
| VR01 | new | 100 | 3.06-3.50 (differs 100) | 19.2-20.1 (differs 100) | faster 5.98x |

### starts

| server | startup s | resident MiB at start (anonymous / file) | peak MiB |
|---|---|---|---|
| rust-fix-vsac | 4.38-4.43 | 1134-1187 (1121-1175 / 11-12) | 4586-4710 |
<!-- load before: ['2.95', '2.52', '3.28'] -->
| rust-now-vsac | 15.95-16.23 | 2896 (2884-2885 / 11) | 5981-6193 |
<!-- load before: ['2.37', '3.07', '3.22'] -->
