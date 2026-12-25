
### first use, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-now | rust-96 | js-405 | js-main | rust-now vs rust-96 | rust-now vs js-405 | rust-now vs js-main |
|---|---|---|---|---|---|---|---|---|---|
| LK01 | published | 100 | 0.42-0.60 | 0.37-0.51 | 0.78-0.83 | 0.82-0.88 | tie | faster 1.58x | faster 1.67x |
| LK02 | published | 100 | 0.53-0.64 | 0.52-0.53 | 0.70-0.71 | 1.11-2.14 | tie | faster 1.20x | faster 2.77x |
| LK03 | published | 100 | 0.21-0.25 | 0.23-0.30 | 0.37-0.43 | 0.37-0.43 | tie | faster 1.75x | faster 1.73x |
| LK04 | published | 100 | 0.41-0.45 | 0.42-0.44 | 0.37-0.42 | 27.4-42.0 | tie | tie | faster 80.32x |
| LK05 | published | 100 | 0.20-0.26 | 0.19-0.20 | 0.32-0.33 | 0.31-0.39 | slower 1.17x | faster 1.40x | faster 1.52x |
| VC01 | published | 100 | 0.34-0.40 | 0.34-0.36 | 0.47-0.52 | 0.45-0.47 | tie | faster 1.34x | faster 1.24x |
| VC02 | published | 100 | 0.35-0.43 | 0.39-0.41 | 0.45-0.49 | 0.41-0.44 | tie | faster 1.21x | tie |
| VC03 | published | 100 | 0.52-0.53 | 0.36-0.42 | 0.50-0.52 | 1.65-1.71 | slower 1.35x | slower 1.03x | faster 3.18x |
| SS01 | published | 100 | 0.20-0.25 | 0.17-0.22 | 0.33-0.37 | 0.31-0.37 | tie | faster 1.54x | faster 1.50x |
| CM01 | published | 98 | 0.19-0.28 (differs 98) | 0.23-0.26 | 0.62-0.69 | 2.68-3.20 | tie (answer counts differ) | faster 2.79x (answer counts differ) | faster 12.50x (answer counts differ) |
| CM02 | published | 85 | 0.26-0.29 (differs 85) | 0.23-0.24 | 0.46-0.51 | 0.47-0.51 | slower 1.17x (answer counts differ) | faster 1.75x (answer counts differ) | faster 1.77x (answer counts differ) |
| FS01 | published | 88 | 5.84-6.13 (differs 3) | 0.24-0.29 (differs 3) | 1.24-1.39 | 1.27-1.34 | slower 22.45x | slower 4.54x (answer counts differ) | slower 4.59x (answer counts differ) |
| EX01 | published | 100 | 2.91-3.05 (differs 82) | 2.92-3.38 (differs 82) | 4.97-5.19 | 33.6-33.9 | tie | faster 1.71x (answer counts differ) | faster 11.34x (answer counts differ) |
| EX02 | published | 100 | 0.65-0.69 (differs 46) | 0.66-0.68 (differs 46) | 0.85-0.90 (differs 19) | 5.37-5.40 | tie | faster 1.31x (answer counts differ) | faster 8.09x (answer counts differ) |
| EX03 | published | 100 | 2.88-3.40 | 2.74-3.14 | 12.1-12.4 | 8.99-9.43 | tie | faster 3.90x | faster 2.93x |
| EX04 | published | 19 | 12.7-20.3 | 13.6-18.0 | 177-191 | 274-283 | tie | faster 11.18x | faster 16.90x |
| EX05 | published | 81 | 0.77-0.90 (differs 6) | 0.73-0.81 (differs 6) | 0.79-0.89 (differs 2) | 391-401 | tie | tie (answer counts differ) | faster 473.84x (answer counts differ) |
| EX06 | published | 19 | 0.94-1.17 (differs 18) | 0.73-0.96 (differs 18) | 1.54-3.25 | 276-283 | tie | faster 2.26x (answer counts differ) | faster 264.70x (answer counts differ) |
| EX07 | published | 86 | 5.53-6.05 (differs 40) | 5.07-5.72 (differs 40) | 17.7-18.7 (differs 40) | 84.2-89.6 | tie | faster 3.14x | faster 15.00x (answer counts differ) |
| EX08 | published | 100 | 1.57-1.72 | 1.60-1.74 | 7.35-7.72 | 15.6-15.9 | tie | faster 4.59x | faster 9.58x |
| LK01 | generated | 100 | 0.44-0.50 | 0.35-0.53 | 0.51-0.54 | 0.46-0.50 | tie | faster 1.12x | tie |
| LK02 | generated | 100 | 0.41-0.51 | 0.41-0.46 | 0.48-0.51 | 0.90-1.10 | tie | tie | faster 2.19x |
| LK03 | generated | 100 | 0.24-0.25 | 0.22-0.25 | 0.31-0.40 | 0.34-0.41 | tie | faster 1.44x | faster 1.56x |
| LK04 | generated | 100 | 0.40-0.40 | 0.36-0.39 | 0.36-0.46 | 31.9-32.6 | slower 1.06x | tie | faster 80.48x |
| LK05 | generated | 100 | 0.19-0.24 | 0.20-0.23 | 0.30-0.38 | 0.30-0.41 | tie | faster 1.60x | faster 1.66x |
| VC01 | generated | 100 | 0.39-0.43 | 0.34-0.39 | 0.39-0.46 | 0.41-0.45 | slower 1.14x | tie | tie |
| VC02 | generated | 100 | 0.31-0.40 | 0.35-0.37 | 0.44-0.47 | 0.42-0.43 | tie | faster 1.28x | faster 1.20x |
| VC03 | generated | 87 | 0.49-0.61 | 0.39-0.41 | 0.47-0.54 | 0.52-0.53 | slower 1.37x | tie | tie |
| SS01 | generated | 100 | 0.20-0.23 | 0.23-0.24 | 0.30-0.38 | 0.30-0.39 | tie | faster 1.58x | faster 1.57x |
| CM01 | generated | 100 | 0.20-0.26 (differs 100) | 0.23-0.24 | 0.59-0.62 | 2.70-3.03 | tie (answer counts differ) | faster 2.64x (answer counts differ) | faster 12.50x (answer counts differ) |
| CM02 | generated | 56 | 0.23-0.27 (differs 56) | 0.21-0.24 | 0.44-0.49 | 0.50-0.54 | tie (answer counts differ) | faster 1.86x (answer counts differ) | faster 2.06x (answer counts differ) |
| FS01 | generated | 100 | 6.59-7.00 (differs 8) | 0.29-0.31 (differs 8) | 1.19-1.20 | 1.25-1.51 | slower 22.65x | slower 5.69x (answer counts differ) | slower 4.91x (answer counts differ) |
| EX01 | generated | 100 | 1.11-1.20 (differs 28) | 0.80-1.06 (differs 28) | 1.58-1.78 | 6.73-7.52 | slower 1.24x | faster 1.45x (answer counts differ) | faster 6.15x (answer counts differ) |
| EX02 | generated | 100 | 0.51-0.54 (differs 53) | 0.41-0.55 (differs 53) | 0.71-1.13 (differs 22) | 1.14-1.52 | tie | faster 1.75x (answer counts differ) | faster 2.54x (answer counts differ) |
| EX03 | generated | 100 | 0.90-0.95 | 0.86-0.99 | 1.73-1.77 | 1.88-2.04 | tie | faster 1.90x | faster 2.13x |
| EX04 | generated | 100 | 1.12-1.17 | 1.09-1.16 | 2.79-2.84 | 5.86-6.93 | tie | faster 2.46x | faster 5.59x |
| EX05 | generated | 74 | 0.53-0.55 (differs 2) | 0.49-0.58 (differs 2) | 0.58-0.76 | 387-406 | tie | faster 1.25x (answer counts differ) | faster 739.06x (answer counts differ) |
| EX06 | generated | 80 | 0.94-0.97 (differs 17) | 1.06-1.09 (differs 17) | 0.59-0.60 | 196-200 | faster 1.13x | slower 1.60x (answer counts differ) | faster 207.53x (answer counts differ) |
| EX07 | generated | 79 | 1.38-1.63 (differs 24) | 1.27-1.40 (differs 24) | 3.66-4.31 (differs 24) | 75.3-90.7 | tie | faster 2.65x | faster 55.16x (answer counts differ) |
| EX08 | generated | 100 | 1.16-1.29 | 1.27-1.32 | 9.91-10.1 | 13.0-14.5 | tie | faster 8.21x | faster 11.27x |
| TR01 | new | 60 | 0.23-0.27 | 0.19-0.24 | 0.58-0.59 | 0.65-0.68 | tie | faster 2.33x | faster 2.65x |
| BV01 | new | 100 | 0.64-0.70 | 0.44-0.60 | 1.28-1.55 | 1.34-1.46 | slower 1.28x | faster 2.12x | faster 2.10x |
| BV02 | new | 100 | 2.45-2.53 | 2.18-2.21 | 3.79-4.45 | 4.15-4.56 | slower 1.14x | faster 1.65x | faster 1.75x |
| SR01 | new | 97 | 13.7-18.2 (differs 6) | 0.15-0.18 (differs 97) | 26.9-28.2 | 29.0-29.2 | slower 98.12x (answer counts differ) | faster 1.73x (answer counts differ) | faster 1.83x (answer counts differ) |
| SR02 | new | 100 | 58.8-59.8 (differs 100) | 0.14-0.15 (differs 100) | 107-116 | 107-110 | slower 406.94x | faster 1.88x (answer counts differ) | faster 1.83x (answer counts differ) |
| SR03 | new | 26 | 715-790 (differs 4) | 0.15-0.17 (differs 26) | 420-432 | 413-433 | slower 4822.77x (answer counts differ) | slower 1.77x (answer counts differ) | slower 1.78x (answer counts differ) |
| MD01 | new | 20 | 0.19-0.29 (differs 20) | 0.24-0.25 (differs 20) | 0.36-0.60 | 0.44-0.61 | tie | faster 2.01x (answer counts differ) | faster 2.20x (answer counts differ) |
| MD02 | new | 20 | 8.52-13.7 (differs 20) | 8.24-8.80 (differs 20) | 6.12-8.42 | 5.85-8.61 | tie | slower 1.53x (answer counts differ) | tie (answer counts differ) |
| LP01 | new | 100 | 0.49-0.62 | 0.46-0.56 | 0.63-0.64 | 0.94-1.27 | tie | faster 1.14x | faster 1.98x |
| LP02 | new | 100 | 0.54-0.57 (differs 35) | 0.55-0.58 (differs 35) | 0.60-0.63 (differs 35) | 0.41-0.63 | tie | faster 1.12x | tie (answer counts differ) |
| EE01 | new | 100 | 2.52-2.83 (differs 29) | 2.46-2.78 (differs 29) | 1.08-1.16 | 3.64-4.60 | tie | slower 2.40x (answer counts differ) | faster 1.54x (answer counts differ) |
| EE02 | new | 100 | 4.28-4.89 (differs 39) | 4.06-4.58 (differs 39) | 1.85-1.89 | 5.35-5.54 | tie | slower 2.45x (answer counts differ) | faster 1.19x (answer counts differ) |
| EE03 | new | 100 | 0.54-0.66 | 0.22-0.23 | 0.62-0.70 | 15.5-17.4 | slower 2.68x | tie | faster 27.43x |
| VR01 | new | 100 | 6.88-6.99 | 0.30-0.33 | 1.15-1.24 | 1.19-1.35 | slower 21.97x | slower 5.81x | slower 5.46x |

### repeat, 1 client (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-now | rust-96 | js-405 | js-main | rust-now vs rust-96 | rust-now vs js-405 | rust-now vs js-main |
|---|---|---|---|---|---|---|---|---|---|
| LK01 | published | 100 | 0.58-0.62 | 0.45-0.50 | 0.56-0.61 | 0.53-0.56 | slower 1.26x | tie | slower 1.10x |
| LK02 | published | 100 | 0.74-0.80 | 0.71-0.75 | 0.64-0.66 | 0.87-1.10 | tie | slower 1.18x | faster 1.28x |
| LK03 | published | 100 | 0.26-0.30 | 0.26-0.29 | 0.34-0.36 | 0.38-0.41 | tie | faster 1.25x | faster 1.41x |
| LK04 | published | 100 | 0.41-0.48 | 0.40-0.45 | 0.38-0.41 | 37.4-40.5 | tie | tie | faster 88.05x |
| LK05 | published | 100 | 0.24-0.28 | 0.20-0.23 | 0.31-0.33 | 0.37-0.38 | slower 1.20x | faster 1.26x | faster 1.47x |
| VC01 | published | 100 | 0.37-0.43 | 0.36-0.36 | 0.45-0.51 | 0.45-0.48 | slower 1.10x | faster 1.20x | faster 1.17x |
| VC02 | published | 100 | 0.33-0.40 | 0.37-0.40 | 0.45-0.49 | 0.43-0.48 | tie | faster 1.27x | faster 1.23x |
| VC03 | published | 100 | 0.53-0.56 | 0.40-0.43 | 0.49-0.55 | 1.64-1.69 | slower 1.31x | tie | faster 3.08x |
| SS01 | published | 100 | 0.23-0.24 | 0.23-0.24 | 0.32-0.39 | 0.31-0.35 | tie | faster 1.54x | faster 1.42x |
| CM01 | published | 98 | 0.23-0.29 (differs 98) | 0.25-0.29 | 0.64-0.68 | 2.68-3.13 | tie (answer counts differ) | faster 2.53x (answer counts differ) | faster 11.17x (answer counts differ) |
| CM02 | published | 85 | 0.25-0.34 (differs 85) | 0.23-0.27 | 0.49-0.53 | 0.46-0.48 | tie (answer counts differ) | faster 1.70x (answer counts differ) | faster 1.57x (answer counts differ) |
| FS01 | published | 88 | 5.59-6.57 (differs 3) | 0.28-0.33 (differs 3) | 1.15-1.26 | 1.20-1.22 | slower 20.11x | slower 5.04x (answer counts differ) | slower 5.03x (answer counts differ) |
| EX01 | published | 100 | 3.43-3.93 (differs 82) | 2.75-3.58 (differs 82) | 4.43-4.64 | 30.3-31.4 | tie | faster 1.23x (answer counts differ) | faster 8.38x (answer counts differ) |
| EX02 | published | 100 | 0.68-0.73 (differs 46) | 0.66-0.73 (differs 46) | 0.77-0.85 (differs 19) | 4.87-5.20 | tie | faster 1.15x (answer counts differ) | faster 7.15x (answer counts differ) |
| EX03 | published | 100 | 3.14-3.20 | 2.91-3.10 | 11.5-12.1 | 8.17-8.44 | slower 1.05x | faster 3.73x | faster 2.62x |
| EX04 | published | 34 | 18.6-23.5 | 20.1-22.5 | 16.0-16.8 | 119-121 | tie | slower 1.28x | faster 5.72x |
| EX05 | published | 99 | 0.91-0.95 (differs 9) | 0.90-0.97 (differs 9) | 0.75-0.77 (differs 2) | 3.80-3.85 | tie | slower 1.22x (answer counts differ) | faster 4.12x (answer counts differ) |
| EX06 | published | 19 | 1.10-1.20 (differs 18) | 0.98-1.19 (differs 18) | 1.39-2.60 | 0.92-1.01 | tie | faster 1.73x (answer counts differ) | slower 1.19x (answer counts differ) |
| EX07 | published | 100 | 4.71-5.45 (differs 43) | 4.66-5.35 (differs 43) | 16.5-16.6 (differs 43) | 48.7-54.9 | tie | faster 3.26x | faster 10.20x (answer counts differ) |
| EX08 | published | 100 | 1.87-2.05 | 1.64-2.07 | 1.86-2.80 | 14.7-14.8 | tie | tie | faster 7.53x |
| LK01 | generated | 100 | 0.54-0.57 | 0.49-0.55 | 0.47-0.51 | 0.45-0.48 | tie | slower 1.13x | slower 1.19x |
| LK02 | generated | 100 | 0.36-0.48 | 0.40-0.46 | 0.47-0.48 | 0.82-0.87 | tie | tie | faster 2.01x |
| LK03 | generated | 100 | 0.25-0.30 | 0.24-0.25 | 0.33-0.36 | 0.35-0.39 | tie | faster 1.27x | faster 1.35x |
| LK04 | generated | 100 | 0.40-0.47 | 0.37-0.44 | 0.36-0.41 | 31.7-38.7 | tie | tie | faster 80.88x |
| LK05 | generated | 100 | 0.24-0.30 | 0.21-0.22 | 0.37-0.38 | 0.34-0.39 | slower 1.28x | faster 1.38x | faster 1.34x |
| VC01 | generated | 100 | 0.38-0.48 | 0.35-0.41 | 0.41-0.46 | 0.44-0.49 | tie | tie | tie |
| VC02 | generated | 100 | 0.32-0.47 | 0.38-0.43 | 0.40-0.47 | 0.43-0.50 | tie | tie | tie |
| VC03 | generated | 87 | 0.51-0.57 | 0.42-0.44 | 0.51-0.53 | 0.48-0.49 | slower 1.25x | tie | slower 1.11x |
| SS01 | generated | 100 | 0.23-0.25 | 0.24-0.25 | 0.37-0.38 | 0.34-0.38 | tie | faster 1.58x | faster 1.49x |
| CM01 | generated | 100 | 0.25-0.28 (differs 100) | 0.23-0.29 | 0.57-0.64 | 2.67-2.97 | tie (answer counts differ) | faster 2.30x (answer counts differ) | faster 10.68x (answer counts differ) |
| CM02 | generated | 56 | 0.29-0.38 (differs 56) | 0.23-0.26 | 0.45-0.49 | 0.48-0.54 | slower 1.36x (answer counts differ) | faster 1.41x (answer counts differ) | faster 1.52x (answer counts differ) |
| FS01 | generated | 100 | 6.52-7.06 (differs 8) | 0.25-0.35 (differs 8) | 1.16-1.69 | 1.28-1.82 | slower 22.58x | slower 4.77x (answer counts differ) | slower 4.38x (answer counts differ) |
| EX01 | generated | 100 | 1.21-1.43 (differs 28) | 1.00-1.09 (differs 28) | 1.47-1.68 | 6.61-6.74 | slower 1.26x | faster 1.19x (answer counts differ) | faster 5.06x (answer counts differ) |
| EX02 | generated | 100 | 0.53-0.56 (differs 53) | 0.55-0.58 (differs 53) | 0.69-0.71 (differs 22) | 1.08-1.11 | tie | faster 1.28x (answer counts differ) | faster 2.00x (answer counts differ) |
| EX03 | generated | 100 | 0.89-1.05 | 0.91-0.94 | 1.53-1.75 | 1.67-2.11 | tie | faster 1.69x | faster 1.94x |
| EX04 | generated | 100 | 1.04-1.26 | 1.09-1.16 | 2.78-2.81 | 3.96-4.17 | tie | faster 2.43x | faster 3.54x |
| EX05 | generated | 100 | 0.58-0.65 (differs 6) | 0.57-0.58 (differs 6) | 0.60-0.78 (differs 4) | 0.96-1.17 | tie | tie (answer counts differ) | faster 1.73x (answer counts differ) |
| EX06 | generated | 100 | 0.92-1.05 (differs 20) | 0.97-1.03 (differs 20) | 0.58-0.60 | 186-187 | tie | slower 1.66x (answer counts differ) | faster 189.39x (answer counts differ) |
| EX07 | generated | 98 | 1.33-1.55 (differs 31) | 1.15-1.45 (differs 31) | 2.88-3.18 (differs 31) | 34.7-36.8 | tie | faster 2.10x | faster 24.81x (answer counts differ) |
| EX08 | generated | 100 | 1.27-1.34 | 1.27-1.37 | 9.70-9.81 | 10.6-10.8 | tie | faster 7.47x | faster 8.21x |
| TR01 | new | 60 | 0.32-0.33 | 0.23-0.30 | 0.49-0.56 | 0.55-0.66 | slower 1.25x | faster 1.60x | faster 1.84x |
| BV01 | new | 100 | 0.75-0.79 | 0.49-0.67 | 1.14-1.41 | 1.19-1.28 | slower 1.32x | faster 1.66x | faster 1.60x |
| BV02 | new | 100 | 2.44-2.54 | 2.13-2.30 | 3.75-3.85 | 4.03-4.33 | slower 1.12x | faster 1.53x | faster 1.68x |
| SR01 | new | 97 | 17.4-18.2 (differs 6) | 0.18-0.23 (differs 97) | 25.4-28.3 | 28.6-29.4 | slower 87.24x (answer counts differ) | faster 1.51x (answer counts differ) | faster 1.63x (answer counts differ) |
| SR02 | new | 100 | 58.8-59.7 (differs 100) | 0.14-0.15 (differs 100) | 101-110 | 107-109 | slower 406.73x | faster 1.78x (answer counts differ) | faster 1.82x (answer counts differ) |
| SR03 | new | 26 | 717-792 (differs 4) | 0.15-0.17 (differs 26) | 408-434 | 410-424 | slower 4723.28x (answer counts differ) | slower 1.79x (answer counts differ) | slower 1.81x (answer counts differ) |
| MD01 | new | 20 | 0.18-0.31 (differs 20) | 0.23-0.25 (differs 20) | 0.48-0.56 | 0.36-0.65 | tie | faster 2.13x (answer counts differ) | faster 2.06x (answer counts differ) |
| MD02 | new | 20 | 11.6-13.8 (differs 20) | 7.64-8.88 (differs 20) | 4.90-8.23 | 5.88-8.07 | slower 1.54x | slower 1.93x (answer counts differ) | slower 1.82x (answer counts differ) |
| LP01 | new | 100 | 0.57-0.63 | 0.49-0.56 | 0.59-0.64 | 0.79-0.87 | slower 1.13x | tie | faster 1.39x |
| LP02 | new | 100 | 0.53-0.59 (differs 35) | 0.56-0.60 (differs 35) | 0.58-0.59 (differs 35) | 0.47-0.67 | tie | tie | tie (answer counts differ) |
| EE01 | new | 100 | 2.29-2.89 (differs 29) | 2.21-2.59 (differs 29) | 1.02-1.06 | 3.27-3.82 | tie | slower 2.50x (answer counts differ) | faster 1.37x (answer counts differ) |
| EE02 | new | 100 | 4.15-5.03 (differs 39) | 4.17-4.47 (differs 39) | 1.79-1.89 | 5.12-5.41 | tie | slower 2.50x (answer counts differ) | faster 1.15x (answer counts differ) |
| EE03 | new | 100 | 0.71-0.72 | 0.24-0.30 | 0.65-0.68 | 14.6-15.9 | slower 2.68x | slower 1.08x | faster 21.25x |
| VR01 | new | 100 | 6.87-6.94 | 0.31-0.34 | 1.26-1.61 | 1.29-1.89 | slower 21.24x | slower 4.81x | slower 4.35x |

### first use, 8 clients (median ms per request, lowest-highest of 3 repeats)

| case | pool | n | rust-now | rust-96 | js-405 | js-main | rust-now vs rust-96 | rust-now vs js-405 | rust-now vs js-main |
|---|---|---|---|---|---|---|---|---|---|
| LK01 | published | 100 | 1.18-1.22 | 1.12-1.20 | 3.57-3.62 | 2.97-3.12 | tie | faster 2.99x | faster 2.53x |
| LK02 | published | 100 | 1.53-1.62 | 1.53-1.65 | 3.83-4.11 | 6.07-6.78 | tie | faster 2.52x | faster 4.08x |
| LK03 | published | 100 | 0.80-0.93 | 0.77-0.85 | 1.83-1.86 | 1.82-1.86 | tie | faster 2.13x | faster 2.12x |
| LK04 | published | 100 | 1.02-1.06 | 0.92-1.05 | 2.05-2.13 | 54.2-59.7 | tie | faster 2.00x | faster 54.61x |
| LK05 | published | 100 | 0.74-0.75 | 0.54-0.67 | 1.70-1.76 | 1.68-1.72 | slower 1.24x | faster 2.32x | faster 2.28x |
| VC01 | published | 100 | 0.94-0.97 | 0.83-0.87 | 2.57-2.57 | 2.37-2.47 | slower 1.13x | faster 2.69x | faster 2.53x |
| VC02 | published | 100 | 0.94-1.01 | 0.91-0.99 | 2.51-4.28 | 2.35-3.23 | tie | faster 3.47x | faster 2.86x |
| VC03 | published | 99 | 1.30-1.40 | 0.88-0.97 | 2.92-3.18 | 16.5-17.4 | slower 1.45x | faster 2.27x | faster 12.58x |
| SS01 | published | 100 | 0.72-0.78 | 0.70-0.77 | 1.66-1.69 | 1.38-1.47 | tie | faster 2.24x | faster 1.90x |
| CM01 | published | 96 | 0.72-0.80 (differs 96) | 0.80-0.84 | 3.80-3.97 | 21.5-25.3 | faster 1.08x (answer counts differ) | faster 5.12x (answer counts differ) | faster 30.89x (answer counts differ) |
| CM02 | published | 85 | 0.77-0.82 (differs 85) | 0.74-0.86 | 2.57-2.81 | 2.52-2.64 | tie (answer counts differ) | faster 3.40x (answer counts differ) | faster 3.26x (answer counts differ) |
| FS01 | published | 92 | 7.36-7.68 (differs 6) | 0.85-1.16 (differs 6) | 7.36-8.33 | 7.79-8.39 | slower 7.50x | tie (answer counts differ) | faster 1.08x (answer counts differ) |
| EX01 | published | 100 | 7.89-9.15 (differs 87) | 7.09-7.74 (differs 87) | 40.1-41.6 | 256-268 | slower 1.15x | faster 4.79x (answer counts differ) | faster 30.73x (answer counts differ) |
| EX02 | published | 99 | 1.60-1.94 (differs 49) | 1.60-2.03 (differs 49) | 5.04-5.25 (differs 13) | 48.4-49.2 | tie | faster 2.90x (answer counts differ) | faster 27.54x (answer counts differ) |
| EX03 | published | 100 | 5.88-6.29 | 5.75-6.09 | 115-122 | 80.3-82.5 | tie | faster 19.51x | faster 13.38x |
| EX04 | published | 37 | 49.1-55.0 | 48.0-54.5 | 3182-3338 | 1950-2013 (differs 2) | tie | faster 62.64x | faster 38.08x (answer counts differ) |
| EX05 | published | 90 | 2.17-2.63 (differs 4) | 2.12-2.18 (differs 4) | 5.14-5.86 | 1404-1662 | tie | faster 2.29x (answer counts differ) | faster 638.22x (answer counts differ) |
| EX06 | published | 19 | 4.71-5.27 (differs 18) | 4.52-6.14 (differs 18) | 10.5-10.9 | 531-588 | tie | faster 2.14x (answer counts differ) | faster 112.27x (answer counts differ) |
| EX07 | published | 100 | 10.7-11.4 (differs 44) | 10.7-11.3 (differs 44) | 185-195 (differs 44) | 674-695 | tie | faster 17.23x | faster 62.06x (answer counts differ) |
| EX08 | published | 100 | 3.46-4.34 | 3.97-4.16 | 147-157 | 298-320 | tie | faster 38.89x | faster 79.25x |
| LK01 | generated | 100 | 1.15-1.58 | 1.22-1.26 | 2.64-2.74 | 2.16-2.73 | tie | faster 1.97x | faster 1.79x |
| LK02 | generated | 100 | 1.12-1.26 | 1.10-1.21 | 2.70-2.81 | 4.88-5.34 | tie | faster 2.31x | faster 4.29x |
| LK03 | generated | 100 | 0.84-0.91 | 0.73-0.87 | 1.61-1.67 | 1.65-1.94 | tie | faster 1.88x | faster 2.06x |
| LK04 | generated | 100 | 0.99-1.12 | 0.93-1.00 | 1.83-1.89 | 54.5-55.8 | tie | faster 1.76x | faster 52.29x |
| LK05 | generated | 100 | 0.67-0.81 | 0.55-0.68 | 1.53-1.59 | 1.58-1.86 | tie | faster 2.10x | faster 2.31x |
| VC01 | generated | 100 | 0.83-0.95 | 0.85-0.91 | 2.21-2.45 | 2.08-2.48 | tie | faster 2.61x | faster 2.55x |
| VC02 | generated | 100 | 0.84-0.96 | 0.83-0.88 | 2.20-2.27 | 2.09-2.51 | tie | faster 2.48x | faster 2.55x |
| VC03 | generated | 73 | 0.99-1.17 | 0.87-0.91 | 2.79-2.94 | 5.75-6.42 | slower 1.22x | faster 2.65x | faster 5.62x |
| SS01 | generated | 100 | 0.70-0.72 | 0.74-0.84 | 1.55-1.59 | 1.33-1.68 | faster 1.10x | faster 2.20x | faster 2.10x |
| CM01 | generated | 100 | 0.76-0.95 (differs 100) | 0.77-0.97 | 3.52-3.57 | 23.9-26.2 | tie (answer counts differ) | faster 4.16x (answer counts differ) | faster 29.34x (answer counts differ) |
| CM02 | generated | 56 | 0.77-0.94 (differs 56) | 0.74-0.85 | 2.81-2.87 | 2.81-3.22 | tie (answer counts differ) | faster 3.33x (answer counts differ) | faster 3.53x (answer counts differ) |
| FS01 | generated | 100 | 8.66-9.48 (differs 4) | 1.05-1.24 (differs 4) | 5.78-6.56 | 6.06-6.10 | slower 7.91x | slower 1.47x (answer counts differ) | slower 1.49x (answer counts differ) |
| EX01 | generated | 100 | 4.88-5.23 (differs 33) | 3.91-4.33 (differs 33) | 23.5-35.8 | 90.8-91.8 | slower 1.23x | faster 5.87x (answer counts differ) | faster 18.07x (answer counts differ) |
| EX02 | generated | 100 | 1.79-1.95 (differs 39) | 1.57-1.82 (differs 39) | 5.00-5.66 (differs 20) | 72.6-73.4 | tie | faster 2.85x (answer counts differ) | faster 38.98x (answer counts differ) |
| EX03 | generated | 100 | 2.50-2.88 | 2.32-2.49 | 35.7-37.0 | 28.7-32.5 | slower 1.12x | faster 13.50x | faster 11.36x |
| EX04 | generated | 97 | 2.81-2.92 | 2.58-3.02 | 98.0-101 | 22.8-24.2 | tie | faster 34.75x | faster 8.19x |
| EX05 | generated | 100 | 1.45-1.58 (differs 8) | 1.53-1.67 (differs 8) | 4.00-4.44 (differs 3) | 897-955 | tie | faster 2.78x (answer counts differ) | faster 610.62x (answer counts differ) |
| EX06 | generated | 100 | 4.02-4.75 (differs 23) | 4.11-4.62 (differs 23) | 3.37-3.52 | 463-487 | tie | slower 1.27x (answer counts differ) | faster 108.28x (answer counts differ) |
| EX07 | generated | 98 | 9.82-11.8 (differs 37) | 8.90-11.1 (differs 37) | 165-172 (differs 37) | 670-731 | tie | faster 15.59x | faster 64.77x (answer counts differ) |
| EX08 | generated | 100 | 3.41-3.48 | 3.59-3.93 | 110-115 | 186-208 | faster 1.09x | faster 32.56x | faster 57.08x |
| TR01 | new | 49 | 0.64-0.88 | 0.75-0.95 | 3.37-3.52 | 3.77-4.23 | tie | faster 4.54x | faster 5.27x |
| BV01 | new | 100 | 1.77-1.85 | 1.66-1.75 | 6.48-7.71 | 6.90-8.24 | slower 1.06x | faster 3.92x | faster 4.18x |
| BV02 | new | 100 | 5.49-6.27 | 4.85-5.32 | 23.0-23.3 | 26.0-28.3 | slower 1.16x | faster 3.93x | faster 4.61x |
| SR01 | new | 97 | 27.0-27.7 (differs 4) | 0.59-0.80 (differs 97) | 138-150 | 139-155 | slower 39.31x (answer counts differ) | faster 5.26x (answer counts differ) | faster 5.37x (answer counts differ) |
| SR02 | new | 100 | 91.8-119 (differs 100) | 0.70-0.75 (differs 100) | 455-628 | 436-544 | slower 145.17x | faster 5.14x (answer counts differ) | faster 4.65x (answer counts differ) |
| SR03 | new | 65 | 1389-1526 (differs 8) | 0.68-0.79 (differs 65) | 2661-2785 | 2581-2874 | slower 1984.91x (answer counts differ) | faster 1.87x (answer counts differ) | faster 1.87x (answer counts differ) |
| MD01 | new | 20 | 0.96-1.27 (differs 20) | 0.87-1.17 (differs 20) | 1.78-2.53 | 2.97-3.33 | tie | faster 1.93x (answer counts differ) | faster 2.82x (answer counts differ) |
| MD02 | new | 20 | 44.6-52.0 (differs 20) | 25.5-38.6 (differs 20) | 36.7-40.0 | 39.9-53.4 | slower 1.51x | slower 1.26x (answer counts differ) | tie (answer counts differ) |
| LP01 | new | 100 | 1.32-1.42 | 1.34-1.41 | 2.50-2.60 | 4.27-4.76 | tie | faster 1.86x | faster 3.30x |
| LP02 | new | 100 | 1.41-1.60 (differs 32) | 1.51-1.55 (differs 32) | 3.59-4.02 (differs 32) | 2.40-3.41 | tie | faster 2.53x | faster 1.93x (answer counts differ) |
| EE01 | new | 100 | 5.10-6.09 (differs 43) | 4.13-5.65 (differs 43) | 8.24-8.58 | 95.0-102 | tie | faster 1.50x (answer counts differ) | faster 17.59x (answer counts differ) |
| EE02 | new | 100 | 8.02-8.70 (differs 40) | 7.49-8.04 (differs 40) | 12.7-13.4 | 86.0-87.0 | tie | faster 1.57x (answer counts differ) | faster 10.35x (answer counts differ) |
| EE03 | new | 100 | 1.43-1.53 | 1.03-1.09 | 3.98-4.03 | 103-125 | slower 1.40x | faster 2.71x | faster 77.16x |
| VR01 | new | 100 | 10.8-11.9 | 1.50-2.08 | 7.93-8.62 | 6.92-8.91 | slower 6.34x | slower 1.37x | slower 1.43x |

### starts

| server | startup s | resident MiB at start (anonymous / file) | peak MiB |
|---|---|---|---|
| rust-now | 10.19-10.27 | 2076-2092 (2064-2080 / 11) | 5291-5365 |
<!-- load before: ['1.80', '2.47', '2.73'] -->
| rust-96 | 10.92-11.03 | 2073-2089 (2062-2077 / 11) | 4940-5039 |
<!-- load before: ['2.93', '2.64', '3.23'] -->
| js-405 | 8.1 | 1850-2379 (1760-2290 / 89) | 4381-5275 |
<!-- load before: ['2.79', '2.59', '2.26'] -->
| js-main | 12.1-13.2 | 2617-3226 (2544-3152 / 73) | 4049-4632 |
<!-- load before: ['2.53', '2.11', '3.34'] -->
