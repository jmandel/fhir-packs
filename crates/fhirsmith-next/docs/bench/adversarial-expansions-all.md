# Adversarial $expand requests: every request

All 413 requests of task 148, columns as in [adversarial-expansions.md](adversarial-expansions.md) (final runs sct2, compose1, others2, eclcurve1, refine1, extra1).

| id | request | Rust ms | cold JS ms | Rust/JS | first sight Rust / JS ms | status Rust/JS | KB Rust / JS | answers |
|---|---|---:|---:|---:|---:|---|---:|---|
| `sct-is-a-root-c10` | include SCT [concept is-a 138875005] (count=10) | 1.4 | 29.0 | 0.05 | 13.3 / 59.8 | 200/200 | 1.4 / 1.4 | same |
| `sct-descendent-of-root-c10` | include SCT [concept descendent-of 138875005] (count=10) | 1.2 | 22.5 | 0.06 | 3.0 / 25.2 | 200/200 | 1.4 / 1.4 | same |
| `sct-generalizes-mi-c100` | include SCT [concept generalizes 22298006] (count=100) | 0.7 | 1.5 | 0.46 | 1.1 / 3.8 | 200/200 | 3.2 / 3.2 | same |
| `sct-generalizes-deepleaf` | include SCT [concept generalizes 1259213003] (count=100) | 0.4 | 0.6 | 0.59 | 0.4 / 2.9 | 200/200 | 1.1 / 1.1 | same |
| `sct-generalizes-root` | include SCT [concept generalizes 138875005] (count=100) | 0.4 | 0.6 | 0.60 | 0.4 / 1.6 | 200/200 | 0.5 / 0.5 | same |
| `sct-desc-leaf-finding-c10` | include SCT [concept descendent-leaf 404684003] (count=10) | 8.2 | 4.9 | 1.68 | 8.6 / 6.6 | 200/200 | 1.5 / 1.5 | same |
| `sct-desc-leaf-finding-c0` | include SCT [concept descendent-leaf 404684003] (count=0) | 1.0 | 4.6 | 0.23 | 1.2 / 6.2 | 200/200 | 0.5 / 0.5 | same |
| `sct-child-of-finding` | include SCT [concept child-of 404684003] (count=1000) | 1.5 | 3.2 | 0.47 | 1.8 / 8.2 | 200/200 | 21.4 / 21.4 | same |
| `sct-isa-22298006-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/22298006 count=100 | 0.8 | 1.9 | 0.44 | 1.0 / 5.7 | 200/200 | 13.0 / 13.0 | same |
| `sct-isa-22298006-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/22298006 count=1000 | 0.9 | 2.0 | 0.48 | 1.0 / 5.7 | 200/200 | 17.5 / 17.5 | same |
| `sct-isa-272379006-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/272379006 count=100 | 0.9 | 1.9 | 0.50 | 1.0 / 4.2 | 200/200 | 9.3 / 9.3 | same |
| `sct-isa-272379006-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/272379006 count=1000 | 4.2 | 11.2 | 0.38 | 6.0 / 22.3 | 200/200 | 136.8 / 136.8 | same |
| `sct-isa-363787002-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/363787002 count=100 | 0.9 | 2.7 | 0.32 | 1.0 / 3.9 | 200/200 | 9.1 / 9.2 | same |
| `sct-isa-363787002-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/363787002 count=1000 | 4.5 | 11.4 | 0.40 | 6.2 / 15.8 | 200/200 | 87.2 / 87.2 | same |
| `sct-isa-373873005-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/373873005 count=100 | 0.9 | 3.9 | 0.23 | 1.1 / 5.1 | 200/200 | 10.3 / 10.3 | same |
| `sct-isa-373873005-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/373873005 count=1000 | 4.5 | 12.8 | 0.35 | 6.6 / 19.5 | 200/200 | 97.4 / 97.4 | same |
| `sct-isa-105590001-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/105590001 count=100 | 0.9 | 4.1 | 0.23 | 1.1 / 5.5 | 200/200 | 9.1 / 9.1 | same |
| `sct-isa-105590001-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/105590001 count=1000 | 4.7 | 13.5 | 0.35 | 5.5 / 16.7 | 200/200 | 85.5 / 85.5 | same |
| `sct-isa-123037004-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/123037004 count=100 | 1.0 | 5.0 | 0.19 | 1.4 / 6.6 | 200/200 | 10.2 / 10.3 | same |
| `sct-isa-123037004-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/123037004 count=1000 | 5.2 | 13.4 | 0.39 | 5.9 / 20.8 | 200/200 | 97.1 / 97.1 | same |
| `sct-isa-71388002-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/71388002 count=100 | 1.0 | 6.5 | 0.15 | 1.2 / 10.4 | 200/200 | 10.2 / 10.2 | same |
| `sct-isa-71388002-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/71388002 count=1000 | 4.7 | 15.2 | 0.31 | 5.5 / 17.9 | 200/200 | 99.5 / 99.5 | same |
| `sct-isa-64572001-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/64572001 count=100 | 1.2 | 9.1 | 0.13 | 1.3 / 10.4 | 200/200 | 9.8 / 9.8 | same |
| `sct-isa-64572001-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/64572001 count=1000 | 6.1 | 18.5 | 0.33 | 6.2 / 22.0 | 200/200 | 93.2 / 93.3 | same |
| `sct-isa-404684003-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/404684003 count=100 | 1.3 | 11.9 | 0.11 | 1.3 / 13.4 | 200/200 | 9.5 / 9.6 | same |
| `sct-isa-404684003-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/404684003 count=1000 | 5.2 | 20.9 | 0.25 | 7.0 / 27.2 | 200/200 | 91.8 / 91.9 | same |
| `sct-isa-138875005-c100` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=100 | 2.1 | 30.0 | 0.07 | 2.4 / 33.7 | 200/200 | 9.7 / 9.7 | same |
| `sct-isa-138875005-c1000` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=1000 | 6.0 | 38.7 | 0.15 | 8.0 / 48.2 | 200/200 | 89.4 / 89.4 | same |
| `sct-isa-root-o0-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=0 | 1.4 | 28.8 | 0.05 | 1.4 / 32.8 | 200/200 | 1.5 / 1.5 | same |
| `sct-isa-root-o1000-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=1000 | 1.3 | 29.0 | 0.04 | 2.1 / 32.6 | 200/200 | 1.6 / 1.6 | same |
| `sct-isa-root-o10000-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=10000 | 1.4 | 28.9 | 0.05 | 1.4 / 33.1 | 200/200 | 1.5 / 1.6 | same |
| `sct-isa-root-o100000-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=100000 | 1.4 | 30.4 | 0.04 | 2.5 / 36.1 | 200/200 | 1.7 / 1.7 | same |
| `sct-isa-root-o300000-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=300000 | 2.0 | 30.0 | 0.07 | 2.0 / 32.9 | 200/200 | 1.5 / 1.5 | same |
| `sct-isa-root-o383340-c10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 offset=383340 | 1.2 | 29.9 | 0.04 | 2.3 / 32.5 | 200/200 | 1.1 / 1.1 | same |
| `sct-all-o0-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=0 | 0.5 | 22.5 | 0.02 | 1.3 / 30.9 | 200/200 | 1.6 / 1.6 | same |
| `sct-all-o10000-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=10000 | 0.4 | 22.4 | 0.02 | 0.7 / 29.5 | 200/200 | 1.7 / 1.7 | same |
| `sct-all-o100000-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=100000 | 0.4 | 22.3 | 0.02 | 1.4 / 26.3 | 200/200 | 2.0 / 2.0 | same |
| `sct-all-o500000-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=500000 | 0.5 | 21.9 | 0.02 | 0.6 / 29.6 | 200/200 | 4.1 / 0.8 | total,codes,expansion-ext |
| `sct-all-o534400-c10` | GET url=http://snomed.info/sct?fhir_vs count=10 offset=534400 | 0.4 | 22.1 | 0.02 | 2.2 / 22.4 | 200/200 | 1.7 / 0.8 | total,codes,expansion-ext |
| `sct-find-minus-dis-o0` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=0) | 4.4 | 3.8 | 1.17 | 4.4 / 5.3 | 200/200 | 1.4 / 1.4 | same |
| `sct-find-text-o0` | include SCT [concept is-a 404684003] (count=10, offset=0, filter=a) | 1.9 | 56.1 | 0.03 | 2.9 / 88.1 | 200/200 | 1.5 / 1.5 | same |
| `sct-find-minus-dis-o10000` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=10000) | 4.0 | 3.7 | 1.06 | 4.5 / 4.5 | 200/200 | 1.5 / 1.5 | same |
| `sct-find-text-o10000` | include SCT [concept is-a 404684003] (count=10, offset=1000, filter=a) | 6.4 | 57.6 | 0.11 | 6.6 / 76.6 | 200/200 | 1.8 / 1.7 | same |
| `sct-find-minus-dis-o100000` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=100000) | 3.9 | 3.6 | 1.06 | 4.2 / 4.1 | 200/200 | 0.6 / 0.6 | same |
| `sct-find-text-o100000` | include SCT [concept is-a 404684003] (count=10, offset=10000, filter=a) | 1.6 | 53.6 | 0.03 | 1.7 / 79.2 | 200/200 | 0.6 / 0.6 | same |
| `sct-find-minus-dis-o128000` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 64572001] (count=10, offset=128000) | 3.9 | 3.6 | 1.08 | 4.9 / 4.2 | 200/200 | 0.6 / 0.6 | same |
| `sct-find-text-o128000` | include SCT [concept is-a 404684003] (count=10, offset=12800, filter=a) | 1.7 | 53.4 | 0.03 | 1.7 / 61.6 | 200/200 | 0.6 / 0.6 | same |
| `sct-isa-root-count1` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=1 | 0.6 | 29.2 | 0.02 | 0.7 / 32.8 | 200/200 | 0.7 / 0.7 | same |
| `sct-isa-root-count10` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10 | 1.2 | 28.9 | 0.04 | 1.3 / 32.8 | 200/200 | 1.5 / 1.5 | same |
| `sct-isa-root-count100` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=100 | 1.8 | 29.9 | 0.06 | 2.6 / 41.5 | 200/200 | 9.7 / 9.7 | same |
| `sct-isa-root-count1000` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=1000 | 6.4 | 42.1 | 0.15 | 6.4 / 47.3 | 200/200 | 89.4 / 89.4 | same |
| `sct-isa-root-count5000` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=5000 | 26.4 | 86.6 | 0.30 | 28.5 / 104 | 200/200 | 451.9 / 451.9 | same |
| `sct-isa-root-count10000` | GET url=http://snomed.info/sct?fhir_vs=isa/138875005 count=10000 | 49.1 | 155 | 0.32 | 54.8 / 324 | 200/200 | 908.0 / 908.1 | same |
| `sct-two-isa-intersect` | include SCT [concept is-a 404684003] [concept is-a 64572001] (count=10) | 9.0 | 6.4 | 1.40 | 9.9 / 9.6 | 200/200 | 1.5 / 1.5 | same |
| `sct-isa-and-inactive` | include SCT [concept is-a 138875005] [inactive = false] (count=10) | 21.5 | 22.4 | 0.96 | 24.8 / 24.6 | 200/200 | 1.4 / 1.4 | same |
| `sct-inactive-true` | include SCT [inactive = true] (count=10) | 6.5 | 4.2 | 1.54 | 7.0 / 7.3 | 200/200 | 3.9 / 3.8 | same |
| `sct-module-intl` | include SCT [moduleId = 900000000000207008] (count=10) | 11.1 | 31.4 | 0.35 | 18.8 / 39.4 | 200/200 | 2.5 / 2.5 | same |
| `sct-module-us` | include SCT\|20260901 [moduleId = 731000124108] (count=10) | 1.0 | 1.5 | 0.64 | 5.4 / 28.9 | 200/200 | 2.9 / 2.9 | same |
| `sct-isa-and-module-us` | include SCT\|20260901 [concept is-a 404684003] [moduleId = 731000124108] (count=10) | 0.8 | 1.0 | 0.80 | 4.8 / 1.8 | 200/200 | 1.5 / 1.5 | same |
| `sct-three-filters` | include SCT [concept is-a 404684003] [concept is-a 64572001] [inactive = false] (count=10) | 13.7 | 6.3 | 2.20 | 15.7 / 6.5 | 200/200 | 1.5 / 1.5 | same |
| `sct-regex-code` | include SCT [code regex 1.*5] (count=10) | 0.4 | 0.8 | 0.55 | 0.5 / 2.1 | 422/422 | 0.4 / 0.4 | same |
| `sct-regex-concept-isa` | include SCT [concept is-a 404684003] [concept regex ^4.*] (count=10) | 0.4 | 0.7 | 0.56 | 0.4 / 1.0 | 422/422 | 0.4 / 0.4 | same |
| `sct-exists-parent` | include SCT [parent exists true] (count=10) | 0.4 | 0.7 | 0.50 | 0.4 / 1.2 | 422/422 | 0.4 / 0.4 | same |
| `sct-isa-not-in-refset` | include SCT [concept is-a 404684003] [concept not-in 723264001] (count=10) | 5.9 | 0.7 | 8.10 | 6.4 / 1.1 | 200/422 | 1.4 / 0.4 | status,type |
| `sct-refset-in` | include SCT [concept in 723264001] (count=10) | 0.9 | 2.0 | 0.43 | 1.8 / 2.7 | 200/200 | 1.6 / 1.6 | same |
| `sct-fhirvs-refset` | GET url=http://snomed.info/sct?fhir_vs=refset/723264001 count=10 | 0.9 | 2.1 | 0.44 | 2.5 / 2.7 | 200/200 | 1.6 / 1.7 | same |
| `sct-fhirvs-refset-all` | GET url=http://snomed.info/sct?fhir_vs=refset count=10 | 0.5 | 1.0 | 0.56 | 0.6 / 2.8 | 200/200 | 1.5 / 1.6 | same |
| `sct-ecl-star` | include SCT [constraint = *] (count=10) | 0.5 | 31.2 | 0.01 | 0.8 / 32.9 | 200/200 | 2.5 / 2.5 | same |
| `sct-ecl-star-c0` | include SCT [constraint = *] (count=0) | 0.4 | 30.8 | 0.01 | 0.4 / 31.5 | 200/200 | 0.5 / 0.5 | same |
| `sct-ecl-desc-root` | include SCT [constraint = << 138875005] (count=10) | 1.4 | 29.7 | 0.05 | 1.8 / 51.1 | 200/200 | 1.4 / 1.4 | same |
| `sct-ecl-minus` | include SCT [constraint = << 404684003 MINUS << 64572001] (count=10) | 4.7 | 3.7 | 1.27 | 5.2 / 4.6 | 200/200 | 1.4 / 1.4 | same |
| `sct-ecl-or10` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (154 chars)] (count=10) | 84.6 | 11.9 | 7.10 | 86.4 / 13.1 | 200/200 | 1.3 / 1.3 | same |
| `sct-ecl-or100` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (1606 chars)] (count=10) | 9,457 | 72.5 | 130.40 | 9,562 / 85.4 | 200/200 | 1.3 / 1.3 | same |
| `sct-ecl-refine-site` | include SCT [constraint = < 404684003 : 363698007 = << 39057004] (count=10) | 2.0 | 1.2 | 1.72 | 2.0 / 6.0 | 200/200 | 1.5 / 1.5 | same |
| `sct-ecl-refine-any-site` | include SCT [constraint = < 404684003 : 363698007 = *] (count=10) | 110 | 5.6 | 19.50 | 112 / 7.1 | 200/200 | 1.4 / 1.4 | same |
| `sct-ecl-refine-any-site-c0` | include SCT [constraint = < 404684003 : 363698007 = *] (count=0) | 1.5 | 5.7 | 0.27 | 1.6 / 5.8 | 200/200 | 0.5 / 0.5 | same |
| `sct-ecl-refine-ingredient` | include SCT [constraint = << 373873005 : 127489000 = *] (count=10) | 20.6 | 1.8 | 11.25 | 21.8 / 2.7 | 200/200 | 1.5 / 1.5 | same |
| `sct-ecl-refine-ingredient-c0` | include SCT [constraint = << 373873005 : 127489000 = *] (count=0) | 0.7 | 1.6 | 0.43 | 0.7 / 2.3 | 200/200 | 0.5 / 0.5 | same |
| `sct-ecl-refine-two` | include SCT [constraint = < 404684003 : { 363698007 = *, 116676008 = * }] (count=10) | 231 | 5.9 | 38.84 | 233 / 12.6 | 200/500 | 1.5 / 0.3 | status,type |
| `sct-ecl-reverse` | include SCT [constraint = < 105590001 : R 127489000 = *] (count=10) | 14.1 | 634 | 0.02 | 14.8 / 649 | 200/200 | 1.3 / 1.3 | same |
| `sct-ecl-reverse-c0` | include SCT [constraint = < 105590001 : R 127489000 = *] (count=0) | 0.5 | 634 | 0.00 | 0.5 / 639 | 200/200 | 0.5 / 0.5 | same |
| `sct-ecl-memberof` | include SCT [constraint = ^ 723264001] (count=10) | 1.0 | 2.4 | 0.43 | 1.2 / 2.7 | 200/200 | 1.6 / 1.6 | same |
| `sct-ecl-ancestors` | include SCT [constraint = >> 22298006] (count=10) | 0.5 | 1.0 | 0.55 | 0.7 / 1.4 | 200/200 | 1.4 / 1.4 | same |
| `sct-ecl-and` | include SCT [constraint = << 404684003 AND << 64572001 AND ^ 723264001] (count=10) | 4.6 | 0.8 | 5.93 | 4.9 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `sct-ecl-desc-term` | include SCT [constraint = << 404684003 {{ term = "heart" }}] (count=10) | 8.8 | 22.1 | 0.40 | 12.5 / 29.4 | 200/200 | 1.5 / 1.5 | same |
| `sct-ecl-dotted` | include SCT [constraint = << 404684003 . 363698007] (count=10) | 109 | 270 | 0.40 | 110 / 274 | 200/200 | 1.5 / 1.5 | same |
| `sct-ecl-dotted-c0` | include SCT [constraint = << 404684003 . 363698007] (count=0) | 0.6 | 265 | 0.00 | 0.6 / 266 | 200/200 | 0.5 / 0.5 | same |
| `sct-ecl-cardinality` | include SCT [constraint = < 404684003 : [2..*] 363698007 = *] (count=10) | 109 | 243 | 0.45 | 110 / 266 | 200/200 | 1.5 / 1.5 | same |
| `sct-fhirvs-ecl-refine` | GET url=http://snomed.info/sct?fhir_vs=ecl/%3C%204046… (80 chars) count=10 | 2.5 | 5.9 | 0.43 | 2.6 / 7.0 | 200/200 | 1.5 / 1.5 | same |
| `sct-text-root-a` | include SCT [concept is-a 138875005] (count=10, filter=a) | 2.5 | 82.3 | 0.03 | 3.5 / 121 | 200/200 | 1.3 / 1.3 | same |
| `sct-text-root-the` | include SCT [concept is-a 138875005] (count=10, filter=the) | 3.8 | 101 | 0.04 | 4.0 / 133 | 200/200 | 1.3 / 1.3 | same |
| `sct-text-root-heart` | include SCT [concept is-a 138875005] (count=10, filter=heart) | 1.5 | 16.9 | 0.09 | 1.7 / 22.5 | 200/200 | 1.4 / 1.4 | same |
| `sct-text-root-acute` | include SCT [concept is-a 138875005] (count=10, filter=acute) | 2.0 | 24.1 | 0.08 | 2.4 / 32.2 | 200/200 | 1.4 / 1.4 | same |
| `sct-text-root-many` | include SCT [concept is-a 138875005] (count=10, filter=acute myocardial infarction of anterior wall involving) | 0.7 | 1.3 | 0.59 | 0.8 / 2.1 | 200/200 | 1.1 / 1.1 | same |
| `sct-text-root-nonascii` | include SCT [concept is-a 138875005] (count=10, filter=ménière) | 0.9 | 1.5 | 0.62 | 1.0 / 2.1 | 200/200 | 1.6 / 1.6 | same |
| `sct-text-root-cjk` | include SCT [concept is-a 138875005] (count=10, filter=心) | 0.4 | 0.7 | 0.58 | 0.4 / 0.9 | 200/200 | 0.6 / 0.6 | same |
| `sct-text-root-none` | include SCT [concept is-a 138875005] (count=10, filter=zzqqxx) | 0.4 | 0.6 | 0.58 | 0.4 / 0.8 | 200/200 | 0.6 / 0.6 | same |
| `sct-text-root-digit` | include SCT [concept is-a 138875005] (count=10, filter=1) | 167 | 190 | 0.88 | 169 / 226 | 200/200 | 1.5 / 1.5 | same |
| `sct-text-root-prefixq` | include SCT [concept is-a 138875005] (count=10, filter=q) | 1.1 | 3.2 | 0.36 | 1.3 / 3.3 | 200/200 | 1.4 / 1.4 | same |
| `sct-text-finding-a-c1000` | include SCT [concept is-a 404684003] (count=1000, filter=a) | 11.1 | 69.6 | 0.16 | 11.5 / 75.7 | 200/200 | 98.0 / 97.9 | same |
| `sct-text-all-a-c0` | include SCT (count=0, filter=a) | 1.3 | 9.9 | 0.13 | 1.3 / 9.9 | 200/200 | 0.6 / 0.6 | same |
| `sct-text-finding-heart-c1000` | include SCT [concept is-a 404684003] (count=1000, filter=heart) | 5.5 | 21.7 | 0.25 | 5.5 / 28.2 | 200/200 | 89.7 / 89.7 | same |
| `sct-text-all-heart-c0` | include SCT (count=0, filter=heart) | 0.7 | 4.1 | 0.18 | 0.7 / 4.5 | 200/200 | 0.6 / 0.6 | same |
| `sct-text-nl-hart` | include SCT\|20260930 [concept is-a 404684003] (count=10, filter=hart, displayLanguage=nl) | 2.8 | 22.1 | 0.12 | 7.6 / 88.6 | 200/200 | 1.4 / 1.4 | same |
| `sct-text-ch-herz` | include SCT\|20260607 [concept is-a 404684003] (count=10, filter=herz, displayLanguage=de) | 2.3 | 13.0 | 0.18 | 16.1 / 52.0 | 200/200 | 1.4 / 1.4 | same |
| `sct-text-es-corazon` | include SCT\|20250510 [concept is-a 404684003] (count=10, filter=corazón, displayLanguage=es) | 2.2 | 11.0 | 0.20 | 6.2 / 62.4 | 200/200 | 1.5 / 1.5 | same |
| `sct-desig-find-c1000` | include SCT [concept is-a 404684003] (count=1000, includeDesignations=True) | 16.8 | 32.9 | 0.51 | 18.0 / 55.6 | 200/200 | 430.4 / 430.4 | same |
| `sct-desig-find-c1000-us` | include SCT\|20260901 [concept is-a 404684003] (count=1000, includeDesignations=True) | 17.2 | 34.3 | 0.50 | 19.9 / 98.8 | 200/200 | 430.4 / 430.3 | same |
| `sct-lang-nl-on-intl-c1000` | include SCT [concept is-a 404684003] (count=1000, displayLanguage=nl) | 7.5 | 47.4 | 0.16 | 8.1 / 72.9 | 200/200 | 91.8 / 91.8 | same |
| `sct-lang-nl-on-nl-c1000` | include SCT\|20260930 [concept is-a 404684003] (count=1000, displayLanguage=nl) | 23.4 | 70.3 | 0.33 | 54.1 / 204 | 200/200 | 94.5 / 94.5 | same |
| `sct-lang-mi-on-intl-c1000` | include SCT [concept is-a 404684003] (count=1000, displayLanguage=mi) | 7.6 | 50.6 | 0.15 | 8.7 / 65.5 | 200/200 | 91.8 / 91.8 | same |
| `sct-desig-ch-4lang-c1000` | include SCT\|20260607 [concept is-a 404684003] (count=1000, includeDesignations=True, designation=de, designation=fr, designation=it, designation=en) | 35.8 | 77.5 | 0.46 | 42.4 / 189 | 200/200 | 692.7 / 692.7 | same |
| `sct-desig-be-c1000-lang` | include SCT\|20231115 [concept is-a 404684003] (count=1000, includeDesignations=True, displayLanguage=fr-BE,nl-BE;q=0.5) | 54.5 | 92.1 | 0.59 | 175 / 114 | 200/200 | 757.6 / 757.7 | designations |
| `sct-props-many-c1000` | include SCT [concept is-a 404684003] (count=1000, property=parent, property=child, property=inactive, property=moduleId, property=normalForm, property=normalFormTerse, property=sufficientlyDefined, property=effectiveTime, property=363698007, property=116676008, property=*) | 312 | 343 | 0.91 | 335 / 429 | 200/200 | 2,890.9 / 2,890.9 | same |
| `sct-activeonly-root-c1000` | include SCT [concept is-a 138875005] (count=1000, activeOnly=True) | 7.5 | 39.6 | 0.19 | 8.3 / 57.8 | 200/200 | 89.4 / 89.4 | same |
| `sct-activeonly-all-o100k` | include SCT (count=10, offset=100000, activeOnly=True) | 0.6 | 21.6 | 0.03 | 0.8 / 26.0 | 200/200 | 2.0 / 2.0 | same |
| `sct-excludenested-c1000` | include SCT [concept is-a 404684003] (count=1000, excludeNested=False) | 5.7 | 20.7 | 0.27 | 6.3 / 26.9 | 200/200 | 91.8 / 91.8 | same |
| `sct-includedef-c1000` | include SCT [concept is-a 404684003] (count=1000, includeDefinition=True) | 6.1 | 21.2 | 0.29 | 7.2 / 31.5 | 200/200 | 92.0 / 92.0 | same |
| `sct-2versions-find` | include SCT\|20250201 [concept is-a 404684003]; SCT\|20260701 [concept is-a 404684003] (count=10) | 182 | 72.9 | 2.49 | 230 / 103 | 200/200 | 2.1 / 2.1 | same |
| `sct-4intl-find` | include SCT\|20240201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20260701 [concept is-a 404684003] (count=10) | 629 | 72.8 | 8.65 | 751 / 89.7 | 200/200 | 2.1 / 2.1 | same |
| `sct-9editions-find-c0` | include SCT\|20240201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; … 9 includes in all (count=0) | 1,106 | 8,821 | 0.12 | 1,236 / 9,655 | 422/422 | 0.3 / 1.1 | oo-text |
| `sct-intl-minus-us` | include SCT\|20260901 [concept is-a 404684003] — exclude SCT\|20260701 [concept is-a 404684003] (count=10) | 6.9 | 2,984 | 0.00 | 218 / 3,484 | 200/200 | 2.3 / 2.3 | same |
| `sct-forcever-find` | include SCT [concept is-a 404684003] (count=10, force-system-version=http://snomed.info/sct\|http://snomed.info/sct… (81 chars)) | 1.0 | 10.8 | 0.09 | 1.0 / 12.3 | 200/200 | 1.5 / 1.5 | same |
| `cmp-n1-code-includes` | include SCT 1 codes (count=1000) | 0.6 | 1.1 | 0.53 | 8.2 / 12.5 | 200/200 | 0.5 / 0.5 | same |
| `cmp-n10-code-includes` | include SCT 1 codes ×10 (count=1000) | 0.5 | 1.3 | 0.41 | 0.7 / 5.5 | 200/200 | 1.3 / 1.3 | same |
| `cmp-n100-code-includes` | include SCT 1 codes ×100 (count=1000) | 1.8 | 6.6 | 0.28 | 2.2 / 14.7 | 200/200 | 9.4 / 9.4 | same |
| `cmp-n500-code-includes` | include SCT 1 codes ×500 (count=1000) | 8.6 | 30.2 | 0.28 | 13.1 / 57.7 | 200/200 | 46.0 / 46.0 | same |
| `cmp-n2000-code-includes` | include SCT 1 codes ×2000 (count=1000) | 39.9 | 109 | 0.37 | 41.0 / 114 | 200/200 | 91.7 / 91.7 | same |
| `cmp-one-include-10-codes` | include SCT 10 codes (count=1000) | 0.6 | 1.6 | 0.35 | 0.7 / 2.6 | 200/200 | 1.3 / 1.3 | same |
| `cmp-one-include-100-codes` | include SCT 100 codes (count=1000) | 0.8 | 2.9 | 0.29 | 3.6 / 3.4 | 200/200 | 9.4 / 9.4 | same |
| `cmp-one-include-1000-codes` | include SCT 1000 codes (count=1000) | 6.7 | 21.0 | 0.32 | 6.7 / 21.4 | 200/200 | 91.7 / 91.7 | same |
| `cmp-one-include-5000-codes` | include SCT 5000 codes (count=1000) | 6.7 | 54.5 | 0.12 | 11.0 / 59.7 | 200/200 | 91.7 / 91.7 | same |
| `cmp-n1-isa-includes` | include SCT [concept is-a 118240005] (count=10) | 0.6 | 1.7 | 0.38 | 2.6 / 15.6 | 200/200 | 1.4 / 1.3 | same |
| `cmp-n1-isa-includes-c0` | include SCT [concept is-a 118240005] (count=0) | 0.4 | 0.9 | 0.44 | 0.4 / 2.6 | 200/200 | 0.5 / 0.5 | same |
| `cmp-n10-isa-includes` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 10 includes in all (count=10) | 3.9 | 8.4 | 0.46 | 5.2 / 13.2 | 200/200 | 1.3 / 1.3 | same |
| `cmp-n10-isa-includes-c0` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 10 includes in all (count=0) | 3.0 | 8.2 | 0.37 | 3.3 / 11.3 | 200/200 | 0.5 / 0.5 | same |
| `cmp-n50-isa-includes` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 50 includes in all (count=10) | 5.3 | 11.0 | 0.48 | 5.8 / 17.9 | 200/200 | 1.3 / 1.3 | same |
| `cmp-n50-isa-includes-c0` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 50 includes in all (count=0) | 5.2 | 10.2 | 0.51 | 5.2 / 12.1 | 200/200 | 0.5 / 0.5 | same |
| `cmp-n228-isa-includes` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 228 includes in all (count=10) | 18.3 | 18.7 | 0.98 | 18.3 / 23.1 | 200/200 | 1.3 / 1.3 | same |
| `cmp-n228-isa-includes-c0` | include SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 228 includes in all (count=0) | 18.8 | 18.0 | 1.05 | 18.8 / 22.1 | 200/200 | 0.5 / 0.5 | same |
| `cmp-in-list-10` | include SCT [concept in 404684003,122003,127009,129007,134006,140004,… (72 chars)] (count=10) | 0.5 | 1.7 | 0.32 | 0.5 / 2.3 | 200/200 | 1.4 / 1.4 | same |
| `cmp-in-list-100` | include SCT [concept in 404684003,122003,127009,129007,134006,140004,… (702 chars)] (count=10) | 0.8 | 2.3 | 0.34 | 0.8 / 3.1 | 200/200 | 1.4 / 1.4 | same |
| `cmp-in-list-1000` | include SCT [concept in 404684003,122003,127009,129007,134006,140004,… (7822 chars)] (count=10) | 3.7 | 11.5 | 0.32 | 4.2 / 13.0 | 200/200 | 1.4 / 1.4 | same |
| `cmp-in-list-5000` | include SCT [concept in 404684003,122003,127009,129007,134006,140004,… (42816 chars)] (count=10) | 16.8 | 65.0 | 0.26 | 16.8 / 65.0 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-1-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003] (count=10) | 14.3 | 20.1 | 0.71 | 18.3 / 22.0 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-10-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 10 includes in all (count=10) | 12.8 | 19.3 | 0.67 | 19.2 / 22.8 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-100-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 100 includes in all (count=10) | 17.6 | 23.2 | 0.76 | 18.8 / 26.7 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-250-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 30,002 | 27.4 | 1093.68 | 30,002 / 29.2 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-500-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 500 includes in all (count=10) | 30,002 | 34.1 | 879.58 | 30,002 / 36.6 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-1000-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 1000 includes in all (count=10) | 30,001 | 70.2 | 427.08 | 30,002 / 79.5 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-1000-isa-repeated` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 118240005]; SCT [concept is-a 307824009]; SCT [concept is-a 127357005]; … 1000 includes in all (count=10) | 30,002 | 44.3 | 677.54 | 30,002 / 54.9 | 503/200 | 0.3 / 1.4 | status,type |
| `cmp-root-exclude-1000-same` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 64572001] ×1000 (count=10) | 327 | 51.7 | 6.33 | 362 / 64.6 | 200/200 | 1.4 / 1.4 | same |
| `cmp-root-exclude-one-include-of-1000-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept in 404684003,122003,127009,129007,134006,140004,… (7822 chars)] (count=10) | 15.6 | 33.8 | 0.46 | 15.9 / 42.6 | 200/200 | 1.4 / 1.4 | same |
| `cmp-find-exclude-100-codes` | include SCT [concept is-a 404684003] — exclude SCT 100 codes (count=10) | 253 | 98.5 | 2.57 | 258 / 238 | 200/200 | 1.5 / 1.5 | same |
| `cmp-find-exclude-1000-codes` | include SCT [concept is-a 404684003] — exclude SCT 1000 codes (count=10) | 249 | 117 | 2.12 | 255 / 163 | 200/200 | 1.4 / 1.4 | same |
| `cmp-find-exclude-5000-codes` | include SCT [concept is-a 404684003] — exclude SCT 5000 codes (count=10) | 246 | 306 | 0.80 | 248 / 306 | 200/200 | 1.5 / 1.5 | same |
| `cmp-self-exclude-sct` | include SCT — exclude SCT (count=10) | 885 | 17.8 | 49.66 | 889 / 22.1 | 200/200 | 0.7 / 0.7 | same |
| `cmp-self-exclude-sct-root` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 138875005] (count=10) | 17.3 | 1.0 | 17.71 | 23.0 / 1.7 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-sct-find` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003] (count=10) | 4.2 | 0.9 | 4.65 | 7.9 / 0.9 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-sct-dis` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 64572001] (count=10) | 3.1 | 0.8 | 3.75 | 3.6 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-sct-22298006` | include SCT [concept is-a 22298006] — exclude SCT [concept is-a 22298006] (count=10) | 0.4 | 0.7 | 0.55 | 0.5 / 0.9 | 200/200 | 0.5 / 0.5 | same |
| `cmp-self-exclude-lnc` | include LOINC — exclude LOINC (count=10) | 529 | 19.8 | 26.71 | 529 / 19.8 | 200/200 | 0.4 / 0.4 | same |
| `cmp-self-exclude-rx` | include RxNorm — exclude RxNorm (count=10) | 476 | 1.7 | 276.83 | 476 / 6.4 | 200/200 | 0.4 / 0.4 | same |
| `cmp-root-exclude-finding-o200k` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003] (count=10, offset=200000) | 13.1 | 20.3 | 0.65 | 19.9 / 23.2 | 200/200 | 1.7 / 1.7 | same |
| `cmp-lnc-exclude-chem` | include LOINC — exclude LOINC [CLASS = CHEM] (count=10, offset=100000) | 6.0 | 24.5 | 0.24 | 6.2 / 25.9 | 200/200 | 1.5 / 1.4 | same |
| `imp-chain-small-1` | include vs:csmall0 (count=10, 1 tx-resource value sets) | 0.7 | 2.5 | 0.27 | 0.7 / 8.7 | 200/200 | 1.6 / 1.6 | same |
| `imp-chain-small-4` | include vs:csmall3 (count=10, 4 tx-resource value sets) | 0.7 | 3.7 | 0.20 | 0.8 / 7.6 | 200/200 | 1.8 / 1.8 | same |
| `imp-chain-small-16` | include vs:csmall15 (count=10, 16 tx-resource value sets) | 1.3 | 12.5 | 0.10 | 1.4 / 22.5 | 200/200 | 2.8 / 2.8 | same |
| `imp-chain-small-64` | include vs:csmall63 (count=10, 64 tx-resource value sets) | 3.5 | 43.1 | 0.08 | 4.8 / 50.3 | 200/200 | 6.6 / 6.6 | same |
| `imp-chain-mid-1` | include vs:cmid0 (count=10, 1 tx-resource value sets) | 4.2 | 32.7 | 0.13 | 4.5 / 46.2 | 200/200 | 1.4 / 1.4 | same |
| `imp-chain-mid-4` | include vs:cmid3 (count=10, 4 tx-resource value sets) | 6.2 | 66.6 | 0.09 | 6.9 / 79.2 | 200/200 | 1.6 / 1.6 | same |
| `imp-chain-mid-16` | include vs:cmid15 (count=10, 16 tx-resource value sets) | 16.3 | 285 | 0.06 | 16.3 / 303 | 200/200 | 2.6 / 2.5 | same |
| `imp-chain-mid-64` | include vs:cmid63 (count=10, 64 tx-resource value sets) | 54.8 | 1,131 | 0.05 | 55.7 / 1,347 | 200/200 | 6.3 / 6.3 | same |
| `imp-chain-big-1` | include vs:cbig0 (count=10, 1 tx-resource value sets) | 147 | 1,070 | 0.14 | 147 / 1,070 | 200/200 | 1.4 / 1.4 | same |
| `imp-chain-big-4` | include vs:cbig3 (count=10, 4 tx-resource value sets) | 291 | 2,723 | 0.11 | 291 / 2,736 | 200/200 | 1.7 / 1.7 | same |
| `imp-diamond-1` | include vs:d1-0; vs:d1-1 (count=10, 4 tx-resource value sets) | 45.1 | 226 | 0.20 | 45.1 / 240 | 200/200 | 1.5 / 1.5 | same |
| `imp-diamond-2` | include vs:d2-0; vs:d2-1 (count=10, 6 tx-resource value sets) | 97.5 | 622 | 0.16 | 98.0 / 666 | 200/200 | 1.7 / 1.7 | same |
| `imp-diamond-4` | include vs:d4-0; vs:d4-1 (count=10, 10 tx-resource value sets) | 402 | 2,230 | 0.18 | 402 / 2,230 | 200/200 | 2.0 / 2.0 | same |
| `imp-diamond-6` | include vs:d6-0; vs:d6-1 (count=10, 14 tx-resource value sets) | 1,621 | 9,085 | 0.18 | 1,621 / 9,085 | 200/200 | 2.3 / 2.3 | same |
| `imp-diamond-8` | include vs:d8-0; vs:d8-1 (count=10, 18 tx-resource value sets) | 6,558 | 24,498 | 0.27 | 6,558 / 24,953 | 200/422 | 2.6 / 57.7 | status,type |
| `imp-diamond-10` | include vs:d10-0; vs:d10-1 (count=10, 22 tx-resource value sets) | 26,280 | 23,695 | 1.11 | 26,477 / 23,695 | 200/422 | 2.9 / 57.3 | status,type |
| `imp-diamond-14` | include vs:d14-0; vs:d14-1 (count=10, 30 tx-resource value sets) | 30,005 | 24,981 | 1.20 | 30,005 / 24,981 | 503/422 | 0.3 / 59.4 | status |
| `imp-wide-union-2` | include vs:w0; vs:w1 (count=10, 2 tx-resource value sets) | 6.2 | 43.2 | 0.14 | 6.2 / 43.2 | 200/200 | 1.4 / 1.4 | same |
| `imp-wide-intersect-2` | include vs:w0,w1 (count=10, 2 tx-resource value sets) | 13.2 | 34.7 | 0.38 | 13.2 / 38.7 | 200/200 | 0.9 / 0.9 | same |
| `imp-wide-union-10` | include vs:w0; vs:w1; vs:w2; … 10 includes in all (count=10, 10 tx-resource value sets) | 182 | 1,247 | 0.15 | 182 / 1,249 | 200/200 | 1.5 / 1.5 | same |
| `imp-wide-intersect-10` | include vs:w0,w1,w2… (count=10, 10 tx-resource value sets) | 156 | 1,088 | 0.14 | 156 / 1,112 | 200/200 | 1.2 / 1.2 | same |
| `imp-wide-union-50` | include vs:w0; vs:w1; vs:w2; … 50 includes in all (count=10, 50 tx-resource value sets) | 227 | 1,046 | 0.22 | 227 / 1,065 | 200/200 | 1.5 / 1.5 | same |
| `imp-wide-intersect-50` | include vs:w0,w1,w2… (count=10, 50 tx-resource value sets) | 185 | 1,244 | 0.15 | 185 / 1,322 | 200/200 | 4.2 / 4.2 | same |
| `imp-wide-union-200` | include vs:w0; vs:w1; vs:w2; … 200 includes in all (count=10, 200 tx-resource value sets) | 626 | 1,233 | 0.51 | 626 / 1,257 | 200/200 | 1.5 / 1.5 | same |
| `imp-wide-intersect-200` | include vs:w0,w1,w2… (count=10, 200 tx-resource value sets) | 493 | 3,707 | 0.13 | 495 / 3,718 | 200/200 | 15.6 / 15.5 | same |
| `imp-dis-and-isa-22298006` | include SCT [concept is-a 22298006] vs:cdis1 (count=10, 2 tx-resource value sets) | 619 | 1,491 | 0.41 | 619 / 1,491 | 200/200 | 1.7 / 1.7 | same |
| `imp-root-exclude-imported-dis` | include SCT [concept is-a 138875005] — exclude vs:cdis1 (count=10, 2 tx-resource value sets) | 2,682 | 1,731 | 1.55 | 2,682 / 1,731 | 200/200 | 1.5 / 1.5 | same |
| `imp-root-exclude-imported-finding` | include SCT [concept is-a 138875005] — exclude vs:cfind1 (count=10, 2 tx-resource value sets) | 2,662 | 735 | 3.62 | 2,662 / 735 | 200/422 | 1.5 / 0.7 | status,type |
| `imp-import-too-big` | include vs:cfind1 (count=10, 2 tx-resource value sets) | 0.7 | 721 | 0.00 | 0.8 / 936 | 422/422 | 0.4 / 0.8 | oo-text |
| `imp-core-clinical-findings` | include vs:clinical-findings (count=10) | 0.8 | 708 | 0.00 | 0.8 / 744 | 422/422 | 0.4 / 0.7 | oo-text |
| `imp-core-procedure-and-body-site` | include vs:procedure-code; vs:body-site (count=10) | 162 | 669 | 0.24 | 162 / 679 | 200/200 | 1.7 / 1.6 | same |
| `lnc-all-o0` | include LOINC (count=10, offset=0) | 0.7 | 15.0 | 0.05 | 8.7 / 33.9 | 200/200 | 1.5 / 1.5 | same |
| `lnc-all-o10000` | include LOINC (count=10, offset=10000) | 0.6 | 15.0 | 0.04 | 0.9 / 20.9 | 200/200 | 3.5 / 3.5 | same |
| `lnc-all-o100000` | include LOINC (count=10, offset=100000) | 0.5 | 14.9 | 0.03 | 0.6 / 16.6 | 200/200 | 1.7 / 1.7 | same |
| `lnc-all-o250000` | include LOINC (count=10, offset=250000) | 0.5 | 15.0 | 0.03 | 0.6 / 16.3 | 200/200 | 1.4 / 1.4 | same |
| `lnc-all-c0` | include LOINC (count=0) | 0.3 | 14.8 | 0.02 | 0.3 / 16.2 | 200/200 | 0.4 / 0.4 | same |
| `lnc-all-c1000` | include LOINC (count=1000) | 8.2 | 26.2 | 0.31 | 9.7 / 89.8 | 200/200 | 114.1 / 114.1 | same |
| `lnc-all-c10000` | include LOINC (count=10000) | 94.4 | 164 | 0.58 | 106 / 206 | 200/200 | 1,428.6 / 1,428.5 | same |
| `lnc-class-chem-c10` | include LOINC [CLASS = CHEM] (count=10) | 5.2 | 6.0 | 0.86 | 6.1 / 14.2 | 200/200 | 1.5 / 1.5 | same |
| `lnc-class-chem-c1000` | include LOINC [CLASS = CHEM] (count=1000) | 14.6 | 18.7 | 0.78 | 14.6 / 56.6 | 200/200 | 144.5 / 144.5 | same |
| `lnc-scale-qn-c10` | include LOINC [SCALE_TYP = Qn] (count=10) | 18.9 | 23.0 | 0.82 | 18.9 / 24.4 | 200/200 | 1.4 / 1.4 | same |
| `lnc-scale-qn-c1000` | include LOINC [SCALE_TYP = Qn] (count=1000) | 11.9 | 35.2 | 0.34 | 11.9 / 40.0 | 200/200 | 124.3 / 124.3 | same |
| `lnc-system-bld-c10` | include LOINC [SYSTEM = Bld] (count=10) | 1.0 | 1.7 | 0.60 | 1.1 / 34.1 | 200/200 | 1.8 / 1.8 | same |
| `lnc-system-bld-c1000` | include LOINC [SYSTEM = Bld] (count=1000) | 13.0 | 13.9 | 0.94 | 13.0 / 14.4 | 200/200 | 126.9 / 126.9 | same |
| `lnc-component-glucose-c10` | include LOINC [COMPONENT = Glucose] (count=10) | 2.1 | 2.8 | 0.75 | 2.7 / 3.4 | 200/200 | 2.4 / 2.4 | same |
| `lnc-component-glucose-c1000` | include LOINC [COMPONENT = Glucose] (count=1000) | 2.2 | 3.3 | 0.66 | 2.4 / 3.8 | 200/200 | 13.7 / 13.7 | same |
| `lnc-status-active-c10` | include LOINC [STATUS = ACTIVE] (count=10) | 5.4 | 8.8 | 0.62 | 6.5 / 9.9 | 200/200 | 1.2 / 1.2 | same |
| `lnc-status-active-c1000` | include LOINC [STATUS = ACTIVE] (count=1000) | 11.3 | 19.7 | 0.57 | 11.3 / 21.2 | 200/200 | 83.7 / 83.7 | same |
| `lnc-classtype-1-c10` | include LOINC [CLASSTYPE = 1] (count=10) | 2.1 | 4.4 | 0.49 | 2.1 / 5.2 | 200/200 | 1.9 / 1.9 | same |
| `lnc-classtype-1-c1000` | include LOINC [CLASSTYPE = 1] (count=1000) | 12.3 | 16.5 | 0.74 | 12.3 / 24.8 | 200/200 | 132.6 / 132.6 | same |
| `lnc-orderobs-both-c10` | include LOINC [ORDER_OBS = Both] (count=10) | 1.8 | 3.8 | 0.48 | 1.8 / 4.4 | 200/200 | 1.9 / 1.9 | same |
| `lnc-orderobs-both-c1000` | include LOINC [ORDER_OBS = Both] (count=1000) | 9.8 | 15.5 | 0.63 | 9.8 / 17.7 | 200/200 | 125.0 / 125.0 | same |
| `lnc-copyright-3rd-c10` | include LOINC [copyright = 3rdParty] (count=10) | 0.8 | 1.4 | 0.60 | 1.0 / 1.7 | 200/200 | 1.5 / 1.5 | same |
| `lnc-copyright-3rd-c1000` | include LOINC [copyright = 3rdParty] (count=1000) | 8.9 | 13.9 | 0.64 | 8.9 / 13.9 | 200/200 | 111.2 / 111.2 | same |
| `lnc-class-regex-c10` | include LOINC [CLASS regex CHEM.*] (count=10) | 1.4 | 2.6 | 0.54 | 1.5 / 16.4 | 200/200 | 1.5 / 1.5 | same |
| `lnc-class-regex-c1000` | include LOINC [CLASS regex CHEM.*] (count=1000) | 12.5 | 15.8 | 0.79 | 12.5 / 16.6 | 200/200 | 144.5 / 144.5 | same |
| `lnc-component-regex-c10` | include LOINC [COMPONENT regex .*ose.*] (count=10) | 22.4 | 175 | 0.13 | 24.1 / 209 | 200/200 | 1.6 / 1.6 | same |
| `lnc-component-regex-c1000` | include LOINC [COMPONENT regex .*ose.*] (count=1000) | 9.6 | 182 | 0.05 | 9.6 / 197 | 200/200 | 139.4 / 139.4 | same |
| `lnc-code-regex-c10` | include LOINC [code regex 1.*-9] (count=10) | 0.5 | 1.1 | 0.48 | 0.6 / 3.6 | 422/422 | 0.4 / 0.4 | same |
| `lnc-code-regex-c1000` | include LOINC [code regex 1.*-9] (count=1000) | 0.4 | 0.7 | 0.55 | 0.4 / 1.0 | 422/422 | 0.4 / 0.4 | same |
| `lnc-units-exists-c10` | include LOINC [EXAMPLE_UNITS exists true] (count=10) | 1.4 | 2.8 | 0.52 | 1.4 / 3.1 | 200/200 | 1.4 / 1.4 | same |
| `lnc-units-exists-c1000` | include LOINC [EXAMPLE_UNITS exists true] (count=1000) | 10.8 | 14.8 | 0.73 | 10.8 / 15.7 | 200/200 | 125.5 / 125.5 | same |
| `lnc-class-in-c10` | include LOINC [CLASS in CHEM,HEM/BC,MICRO,SERO,DRUG/TOX,PANEL.CHEM,UA] (count=10) | 34.6 | 37.2 | 0.93 | 34.6 / 39.3 | 200/200 | 1.6 / 1.6 | same |
| `lnc-class-in-c1000` | include LOINC [CLASS in CHEM,HEM/BC,MICRO,SERO,DRUG/TOX,PANEL.CHEM,UA] (count=1000) | 12.5 | 49.2 | 0.25 | 12.5 / 51.0 | 200/200 | 135.3 / 135.3 | same |
| `lnc-five-props-c10` | include LOINC [CLASS = CHEM] [SCALE_TYP = Qn] [SYSTEM = Ser/Plas] [STATUS = ACTIVE] [ORDER_OBS = Both] (count=10) | 2.3 | 25.7 | 0.09 | 2.3 / 27.3 | 200/200 | 1.5 / 1.5 | same |
| `lnc-five-props-c1000` | include LOINC [CLASS = CHEM] [SCALE_TYP = Qn] [SYSTEM = Ser/Plas] [STATUS = ACTIVE] [ORDER_OBS = Both] (count=1000) | 15.8 | 37.9 | 0.42 | 15.8 / 41.4 | 200/200 | 113.7 / 113.7 | same |
| `lnc-isa-lp-chem-c10` | include LOINC [concept is-a LP7786-9] (count=10) | 1.2 | 2.4 | 0.51 | 1.2 / 3.0 | 200/200 | 1.1 / 1.1 | same |
| `lnc-isa-lp-chem-c1000` | include LOINC [concept is-a LP7786-9] (count=1000) | 8.1 | 20.4 | 0.40 | 8.1 / 22.5 | 200/200 | 80.3 / 80.3 | same |
| `lnc-ancestor-lp-c10` | include LOINC [ancestor = LP7786-9] (count=10) | 1.5 | 2.2 | 0.68 | 1.5 / 2.5 | 200/200 | 1.1 / 1.1 | same |
| `lnc-ancestor-lp-c1000` | include LOINC [ancestor = LP7786-9] (count=1000) | 7.6 | 13.3 | 0.57 | 7.6 / 13.3 | 200/200 | 80.4 / 80.4 | same |
| `lnc-in-1000-c10` | include LOINC [concept in 100000-9,100001-7,100002-5,100003-3,100004-1,… (8888 chars)] (count=10) | 3.8 | 7.4 | 0.51 | 5.0 / 9.9 | 200/200 | 1.5 / 1.4 | same |
| `lnc-in-1000-c1000` | include LOINC [concept in 100000-9,100001-7,100002-5,100003-3,100004-1,… (8888 chars)] (count=1000) | 9.4 | 17.5 | 0.54 | 9.4 / 18.9 | 200/200 | 114.2 / 114.2 | same |
| `lnc-notin-1000-c10` | include LOINC [concept not-in 100000-9,100001-7,100002-5,100003-3,100004-1,… (8888 chars)] (count=10) | 0.5 | 3.3 | 0.16 | 0.5 / 12.1 | 422/422 | 9.1 / 9.1 | same |
| `lnc-notin-1000-c1000` | include LOINC [concept not-in 100000-9,100001-7,100002-5,100003-3,100004-1,… (8888 chars)] (count=1000) | 0.4 | 2.3 | 0.16 | 0.4 / 4.2 | 422/422 | 9.1 / 9.1 | same |
| `lnc-text-a` | include LOINC (count=10, filter=a) | 29.0 | 182 | 0.16 | 36.9 / 275 | 200/200 | 1.1 / 1.0 | same |
| `lnc-text-glucose` | include LOINC (count=10, filter=glucose) | 7.4 | 64.5 | 0.12 | 8.2 / 79.5 | 200/200 | 2.4 / 2.4 | same |
| `lnc-text-many` | include LOINC (count=10, filter=glucose serum plasma mass volume) | 3.0 | 21.5 | 0.14 | 4.4 / 33.3 | 200/200 | 2.4 / 2.4 | same |
| `lnc-text-nonascii` | include LOINC (count=10, filter=Glukose) | 0.4 | 0.9 | 0.42 | 0.4 / 1.1 | 200/200 | 0.4 / 0.4 | same |
| `lnc-text-cjk` | include LOINC (count=10, filter=葡萄糖) | 0.4 | 0.9 | 0.42 | 0.5 / 1.3 | 200/200 | 0.4 / 0.4 | same |
| `lnc-text-chem-a` | include LOINC [CLASS = CHEM] (count=10, filter=a) | 3.0 | 186 | 0.02 | 3.0 / 199 | 200/200 | 2.6 / 2.6 | same |
| `lnc-text-de-glukose` | include LOINC (count=10, filter=Glukose, displayLanguage=de-DE) | 0.4 | 5.3 | 0.07 | 0.4 / 5.6 | 200/200 | 0.4 / 0.4 | same |
| `lnc-text-zh` | include LOINC (count=10, filter=葡萄糖, displayLanguage=zh-CN) | 2.2 | 24.1 | 0.09 | 9.0 / 26.7 | 200/200 | 1.7 / 1.7 | same |
| `lnc-desig-c1000` | include LOINC [CLASS = CHEM] (count=1000, includeDesignations=True) | 52.0 | 56.3 | 0.92 | 75.0 / 75.6 | 200/200 | 1,700.3 / 1,700.3 | same |
| `lnc-lang-zh-c1000` | include LOINC [CLASS = CHEM] (count=1000, displayLanguage=zh-CN) | 55.3 | 96.5 | 0.57 | 80.3 / 96.5 | 200/200 | 144.5 / 144.5 | same |
| `lnc-lang-ar-c1000` | include LOINC [CLASS = CHEM] (count=1000, displayLanguage=ar-JO) | 52.3 | 88.0 | 0.59 | 68.2 / 88.0 | 200/200 | 144.7 / 144.7 | same |
| `lnc-lang-xx-c1000` | include LOINC [CLASS = CHEM] (count=1000, displayLanguage=sw) | 54.3 | 80.4 | 0.68 | 66.1 / 80.4 | 200/200 | 144.5 / 144.5 | same |
| `lnc-desig-langs-c1000` | include LOINC [CLASS = CHEM] (count=1000, includeDesignations=True, designation=de-DE, designation=fr-FR, designation=es-ES, designation=it-IT, designation=nl-NL, designation=zh-CN, designation=ru-RU, designation=pt-BR, designation=tr-TR, designation=ko-KR) | 54.6 | 48.1 | 1.13 | 68.3 / 49.0 | 200/200 | 653.1 / 653.1 | same |
| `lnc-props-c1000` | include LOINC [CLASS = CHEM] (count=1000, property=COMPONENT, property=PROPERTY, property=TIME_ASPCT, property=SYSTEM, property=SCALE_TYP, property=METHOD_TYP, property=CLASS, property=STATUS, property=ORDER_OBS, property=EXAMPLE_UNITS, property=parent, property=child, property=*) | 205 | 222 | 0.92 | 253 / 286 | 200/200 | 5,460.3 / 5,461.4 | properties,expansion-ext |
| `lnc-supp-uz-c1000` | include LOINC\|2.82 [CLASS = CHEM] (count=1000, displayLanguage=uz, includeDesignations=True) | 61.1 | 72.6 | 0.84 | 67.1 / 94.1 | 200/200 | 1,784.2 / 1,784.2 | same |
| `lnc-3versions` | include LOINC\|2.81 [CLASS = CHEM]; LOINC\|2.82 [CLASS = CHEM]; LOINC\|2.83 [CLASS = CHEM] (count=10) | 33.5 | 75.9 | 0.44 | 76.0 / 106 | 200/200 | 1.7 / 1.6 | same |
| `lnc-3versions-all-c0` | include LOINC\|2.81; LOINC\|2.82; LOINC\|2.83 (count=0) | 883 | 1.0 | 906.06 | 975 / 1.2 | 422/200 | 0.3 / 0.5 | status,type |
| `lnc-283-minus-281` | include LOINC\|2.83 — exclude LOINC\|2.81 (count=10) | 2.3 | 4,511 | 0.00 | 107 / 4,786 | 200/200 | 1.5 / 1.5 | same |
| `lnc-activeonly-all-o100k` | include LOINC (count=10, offset=100000, activeOnly=True) | 0.8 | 14.0 | 0.06 | 0.8 / 19.4 | 200/200 | 2.0 / 2.0 | same |
| `rx-all-o0` | include RxNorm (count=10, offset=0) | 3.5 | 12.7 | 0.27 | 5.0 / 17.2 | 200/200 | 2.8 / 2.8 | same |
| `rx-all-o10000` | include RxNorm (count=10, offset=10000) | 4.5 | 12.7 | 0.36 | 5.6 / 13.6 | 200/200 | 2.5 / 2.5 | same |
| `rx-all-o100000` | include RxNorm (count=10, offset=100000) | 3.4 | 12.6 | 0.27 | 3.9 / 13.7 | 200/200 | 1.6 / 1.6 | same |
| `rx-all-o300000` | include RxNorm (count=10, offset=300000) | 2.6 | 12.3 | 0.21 | 2.6 / 13.4 | 200/200 | 0.5 / 0.4 | same |
| `rx-all-c0` | include RxNorm (count=0) | 2.5 | 12.2 | 0.20 | 2.5 / 13.6 | 200/200 | 0.4 / 0.4 | same |
| `rx-all-c10000` | include RxNorm (count=10000) | 77.7 | 227 | 0.34 | 97.7 / 259 | 200/200 | 2,347.5 / 2,347.5 | same |
| `rx-tty-scd-c10` | include RxNorm [TTY = SCD] (count=10) | 2.7 | 3.5 | 0.76 | 5.8 / 4.3 | 200/200 | 3.2 / 3.2 | same |
| `rx-tty-scd-c1000` | include RxNorm [TTY = SCD] (count=1000) | 9.1 | 22.3 | 0.41 | 9.1 / 43.0 | 200/200 | 260.5 / 260.5 | same |
| `rx-tty-in4-c10` | include RxNorm [TTY in SCD,SBD,GPCK,BPCK] (count=10) | 3.5 | 4.4 | 0.80 | 3.8 / 5.3 | 200/200 | 2.8 / 2.8 | same |
| `rx-tty-in4-c1000` | include RxNorm [TTY in SCD,SBD,GPCK,BPCK] (count=1000) | 10.2 | 24.4 | 0.42 | 10.2 / 47.3 | 200/200 | 276.1 / 276.1 | same |
| `rx-sty-c10` | include RxNorm [STY = T200] (count=10) | 6.5 | 11.1 | 0.59 | 6.5 / 12.0 | 200/200 | 2.9 / 2.9 | same |
| `rx-sty-c1000` | include RxNorm [STY = T200] (count=1000) | 12.0 | 29.8 | 0.40 | 12.0 / 30.5 | 200/200 | 256.2 / 256.2 | same |
| `rx-sab-c10` | include RxNorm [SAB = RXNORM] (count=10) | 8.3 | 13.1 | 0.64 | 8.7 / 13.2 | 200/200 | 2.8 / 2.8 | same |
| `rx-sab-c1000` | include RxNorm [SAB = RXNORM] (count=1000) | 11.5 | 29.9 | 0.38 | 11.5 / 29.9 | 200/200 | 233.9 / 233.9 | same |
| `rx-tty-and-sty-c10` | include RxNorm [TTY = SCD] [STY = T200] (count=10) | 3.0 | 3.3 | 0.93 | 3.0 / 3.6 | 200/200 | 3.2 / 3.2 | same |
| `rx-tty-and-sty-c1000` | include RxNorm [TTY = SCD] [STY = T200] (count=1000) | 11.0 | 22.5 | 0.49 | 11.5 / 32.6 | 200/200 | 260.5 / 260.5 | same |
| `rx-has-ingredient-c10` | include RxNorm [has_ingredient = CUI:161] (count=10) | 0.8 | 1.3 | 0.59 | 1.8 / 1.6 | 200/200 | 2.6 / 2.6 | same |
| `rx-has-ingredient-c1000` | include RxNorm [has_ingredient = CUI:161] (count=1000) | 52.6 | 18.1 | 2.90 | 57.7 / 18.1 | 200/200 | 239.7 / 239.7 | same |
| `rx-ingredient-of-c10` | include RxNorm [RELA = has_ingredient] (count=10) | 0.5 | 1.1 | 0.45 | 0.6 / 1.7 | 422/422 | 0.4 / 0.4 | same |
| `rx-ingredient-of-c1000` | include RxNorm [RELA = has_ingredient] (count=1000) | 0.4 | 0.7 | 0.52 | 0.4 / 0.9 | 422/422 | 0.4 / 0.4 | same |
| `rx-in-1000-c10` | include RxNorm [concept in 1000001,1000009,1000013,1000015,1000024,10000… (7838 chars)] (count=10) | 3.4 | 7.1 | 0.48 | 3.4 / 8.2 | 200/200 | 3.2 / 3.2 | same |
| `rx-in-1000-c1000` | include RxNorm [concept in 1000001,1000009,1000013,1000015,1000024,10000… (7838 chars)] (count=1000) | 8.6 | 25.3 | 0.34 | 8.6 / 38.7 | 200/200 | 260.5 / 260.5 | same |
| `rx-notin-1000-c10` | include RxNorm [concept not-in 1000001,1000009,1000013,1000015,1000024,10000… (7838 chars)] (count=10) | 0.5 | 2.6 | 0.19 | 0.9 / 3.4 | 422/422 | 8.0 / 8.0 | same |
| `rx-notin-1000-c1000` | include RxNorm [concept not-in 1000001,1000009,1000013,1000015,1000024,10000… (7838 chars)] (count=1000) | 0.4 | 2.1 | 0.20 | 0.4 / 2.6 | 422/422 | 8.0 / 8.0 | same |
| `rx-text-a` | include RxNorm (count=10, filter=a) | 11.6 | 47.4 | 0.25 | 13.9 / 61.2 | 200/200 | 3.5 / 3.5 | same |
| `rx-text-tablet` | include RxNorm (count=10, filter=oral tablet) | 81.8 | 641 | 0.13 | 84.1 / 701 | 200/200 | 1.9 / 1.9 | same |
| `rx-text-many` | include RxNorm (count=10, filter=acetaminophen 325 MG oral tablet) | 2.2 | 12.6 | 0.18 | 9.5 / 17.3 | 200/200 | 3.2 / 3.2 | same |
| `rx-text-digit` | include RxNorm (count=10, filter=5) | 83.1 | 451 | 0.18 | 83.2 / 462 | 200/200 | 2.1 / 2.0 | same |
| `rx-text-scd-mg` | include RxNorm [TTY = SCD] (count=10, filter=mg) | 108 | 2,141 | 0.05 | 108 / 2,362 | 200/200 | 2.6 / 2.6 | same |
| `rx-props-c1000` | include RxNorm [TTY = SCD] (count=1000, includeDesignations=True, property=TTY, property=STY, property=SAB, property=*) | 97.5 | 115 | 0.85 | 102 / 158 | 200/200 | 2,777.6 / 2,777.6 | same |
| `rx-n500-includes` | include RxNorm 1 codes ×500 (count=1000) | 9.3 | 24.7 | 0.38 | 11.0 / 39.8 | 200/200 | 50.4 / 50.4 | same |
| `ndc-all-o0` | include NDC (count=10, offset=0) | 1.0 | 0.8 | 1.17 | 8.3 / 2.1 | 200/200 | 1.4 / 0.4 | total,codes |
| `ndc-all-o100000` | include NDC (count=10, offset=100000) | 1.1 | 0.5 | 1.95 | 5.3 / 0.9 | 200/200 | 1.5 / 0.4 | total,codes |
| `ndc-all-o1000000` | include NDC (count=10, offset=1000000) | 0.9 | 0.5 | 1.64 | 3.1 / 0.7 | 200/200 | 2.0 / 0.4 | total,codes |
| `ndc-11digit-o500k` | include NDC [code-type = 11-digit] (count=10, offset=500000) | 68.4 | 6,220 | 0.01 | 640 / 6,806 | 200/200 | 4.3 / 4.3 | same |
| `ndc-text-a` | include NDC (count=10, filter=tablet) | 289 | 0.6 | 491.12 | 325 / 0.8 | 200/422 | 2.9 / 0.4 | status,type |
| `icd11-mms-o0` | include ICD-11 mms (count=10, offset=0) | 1.6 | 1,166 | 0.00 | 5.6 / 1,276 | 200/200 | 3.9 / 3.9 | same |
| `icd11-mms-o10000` | include ICD-11 mms (count=10, offset=10000) | 2.3 | 1,149 | 0.00 | 4.3 / 1,211 | 200/200 | 4.0 / 4.0 | same |
| `icd11-mms-o37000` | include ICD-11 mms (count=10, offset=37000) | 1.1 | 4,175 | 0.00 | 2.3 / 4,184 | 200/200 | 3.7 / 3.7 | same |
| `icd11-mms-c10000` | include ICD-11 mms (count=10000) | 1,052 | 4,207 | 0.25 | 1,064 / 4,207 | 200/200 | 3,201.3 / 3,201.3 | same |
| `icd11-mms-text-a` | include ICD-11 mms (count=10, filter=a) | 458 | 616 | 0.74 | 459 / 752 | 200/200 | 4.1 / 3.7 | codes,expansion-ext |
| `icd11-found-o70000` | include http://id.who.int/icd/entity (count=10, offset=70000) | 1.1 | 7,965 | 0.00 | 12.7 / 7,995 | 200/200 | 1.6 / 1.8 | codes |
| `icd11-mms-desig-c1000` | include ICD-11 mms (count=1000, includeDesignations=True, displayLanguage=fr) | 153 | 1,567 | 0.10 | 185 / 1,574 | 200/200 | 3,946.8 / 3,969.1 | designations |
| `ucum-all` | include UCUM (count=10) | 3.3 | 12.5 | 0.27 | 3.6 / 43.8 | 200/200 | 1.6 / 1.6 | same |
| `ucum-canonical-g` | include UCUM [canonical = g] (count=100) | 1.5 | 2.9 | 0.52 | 8.1 / 6.8 | 200/200 | 6.0 / 6.0 | same |
| `ucum-codes-10` | include UCUM 10 codes (count=100) | 0.5 | 0.9 | 0.57 | 0.5 / 2.2 | 200/200 | 1.1 / 1.0 | same |
| `bcp47-all` | include urn:ietf:bcp:47 (count=10) | 1.5 | 4.4 | 0.35 | 2.3 / 10.2 | 200/200 | 1.3 / 1.3 | same |
| `bcp47-exists-region` | include urn:ietf:bcp:47 [region exists true] (count=10) | 0.4 | 0.8 | 0.45 | 0.4 / 1.4 | 422/422 | 0.4 / 0.4 | same |
| `vs-all-languages` | GET url=http://hl7.org/fhir/ValueSet/all-languages count=10 | 1.2 | 4.5 | 0.27 | 1.2 / 8.2 | 200/200 | 1.6 / 1.6 | same |
| `vs-languages` | GET url=http://hl7.org/fhir/ValueSet/languages count=1000 | 2.2 | 3.1 | 0.69 | 2.2 / 4.9 | 200/200 | 4.6 / 4.5 | same |
| `vs-mimetypes` | GET url=http://hl7.org/fhir/ValueSet/mimetypes count=10 | 0.3 | 0.7 | 0.49 | 0.4 / 1.2 | 422/422 | 0.5 / 0.5 | oo-text |
| `vs-ucum-units` | GET url=http://hl7.org/fhir/ValueSet/ucum-units count=1000 | 11.0 | 43.3 | 0.26 | 11.0 / 61.8 | 200/200 | 78.4 / 78.4 | same |
| `vs-ucum-common` | GET url=http://hl7.org/fhir/ValueSet/ucum-common count=10000 | 15.0 | 47.4 | 0.32 | 15.0 / 56.2 | 200/200 | 105.0 / 105.0 | same |
| `vs-v3-actcode` | GET url=http://terminology.hl7.org/ValueSet/v3-ActCode count=10000 | 9.9 | 21.0 | 0.47 | 16.0 / 48.7 | 200/200 | 179.8 / 179.8 | same |
| `vs-v3-actcode-o1000` | GET url=http://terminology.hl7.org/ValueSet/v3-ActCode count=10 offset=1000 | 0.6 | 5.2 | 0.11 | 0.6 / 8.1 | 200/200 | 1.7 / 1.7 | same |
| `vs-iso3166` | GET url=http://hl7.org/fhir/ValueSet/iso3166-1-2 count=1000 | 1.8 | 3.4 | 0.52 | 17.8 / 8.0 | 200/200 | 17.7 / 17.7 | same |
| `vs-jurisdiction` | GET url=http://hl7.org/fhir/ValueSet/jurisdiction count=10000 | 36.7 | 84.6 | 0.43 | 55.9 / 130 | 200/200 | 440.9 / 440.9 | same |
| `vs-currencies` | GET url=http://hl7.org/fhir/ValueSet/currencies count=1000 | 1.7 | 3.0 | 0.55 | 1.9 / 4.4 | 200/200 | 14.5 / 14.5 | same |
| `vs-observation-codes` | GET url=http://hl7.org/fhir/ValueSet/observation-codes count=10 offset=100000 | 0.7 | 14.9 | 0.05 | 0.7 / 22.1 | 200/200 | 2.0 / 2.0 | same |
| `vs-clinical-findings` | GET url=http://hl7.org/fhir/ValueSet/clinical-findings count=1000 | 5.5 | 24.6 | 0.23 | 9.0 / 36.1 | 200/200 | 92.1 / 92.1 | same |
| `vs-procedure-code` | GET url=http://hl7.org/fhir/ValueSet/procedure-code count=1000 | 6.3 | 17.7 | 0.36 | 8.1 / 30.8 | 200/200 | 99.8 / 99.8 | same |
| `vs-medication-codes` | GET url=http://hl7.org/fhir/ValueSet/medication-codes count=1000 | 5.8 | 15.3 | 0.38 | 7.9 / 18.7 | 200/200 | 83.7 / 83.7 | same |
| `vs-body-site` | GET url=http://hl7.org/fhir/ValueSet/body-site count=1000 filter=left | 9.3 | 57.0 | 0.16 | 10.0 / 78.6 | 200/200 | 106.6 / 106.6 | same |
| `vs-condition-code-text` | GET url=http://hl7.org/fhir/ValueSet/condition-code count=100 filter=a | 13.6 | 60.6 | 0.22 | 14.3 / 83.2 | 200/200 | 9.6 / 9.6 | same |
| `ecl-or-desc-2` | include SCT [constraint = << 118240005 OR << 307824009] (count=10) | 0.8 | 1.2 | 0.63 | 9.9 / 25.6 | 200/200 | 1.4 / 1.3 | same |
| `ecl-or-desc-5` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (74 chars)] (count=10) | 17.0 | 9.0 | 1.90 | 19.5 / 17.1 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-10` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (154 chars)] (count=10) | 85.9 | 11.3 | 7.59 | 86.9 / 15.1 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-20` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (311 chars)] (count=10) | 368 | 16.7 | 22.06 | 375 / 19.9 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-40` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (644 chars)] (count=10) | 1,473 | 27.1 | 54.33 | 1,480 / 31.6 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-desc-70` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (1125 chars)] (count=10) | 4,516 | 45.6 | 99.00 | 4,530 / 57.5 | 200/200 | 1.3 / 1.3 | same |
| `ecl-or-self-10` | include SCT [constraint = 404684003 OR 122003 OR 127009 OR 129007 OR 13… (99 chars)] (count=10) | 0.7 | 1.6 | 0.42 | 0.8 / 5.8 | 200/200 | 1.4 / 1.4 | same |
| `ecl-or-self-100` | include SCT [constraint = 404684003 OR 122003 OR 127009 OR 129007 OR 13… (999 chars)] (count=10) | 5.1 | 7.7 | 0.66 | 5.3 / 20.6 | 200/200 | 1.4 / 1.4 | same |
| `ecl-or-self-1000` | include SCT [constraint = 404684003 OR 122003 OR 127009 OR 129007 OR 13… (10819 chars)] (count=10) | 0.5 | 3.6 | 0.13 | 0.5 / 9.2 | 400/400 | 11.0 / 11.0 | oo-text |
| `ecl-or-desc-10-c0` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (154 chars)] (count=0) | 1.2 | 10.9 | 0.11 | 1.6 / 14.6 | 200/200 | 0.5 / 0.5 | same |
| `ecl-or-paren-10` | include SCT [constraint = (<< 118240005 OR << 307824009 OR << 127357005… (156 chars)] (count=10) | 84.5 | 11.7 | 7.20 | 86.7 / 28.4 | 200/200 | 1.3 / 1.3 | same |
| `ecl-and-desc-10` | include SCT [constraint = << 404684003 AND << 404684003 AND << 40468400… (165 chars)] (count=10) | 41.7 | 11.5 | 3.62 | 42.8 / 13.5 | 200/200 | 1.4 / 1.4 | same |
| `ecl-minus-chain-10` | include SCT [constraint = << 404684003 MINUS (<< 118240005 OR << 307824… (175 chars)] (count=10) | 17.6 | 3.9 | 4.53 | 18.4 / 5.2 | 200/200 | 1.4 / 1.4 | same |
| `ecl-or-desc-40-c0` | include SCT [constraint = << 118240005 OR << 307824009 OR << 127357005 … (644 chars)] (count=0) | 1.5 | 27.0 | 0.06 | 1.7 / 28.3 | 200/200 | 0.5 / 0.5 | same |
| `ecl-or-paren-40` | include SCT [constraint = (<< 118240005 OR << 307824009 OR << 127357005… (646 chars)] (count=10) | 1,462 | 27.6 | 53.06 | 1,462 / 36.7 | 200/200 | 1.3 / 1.3 | same |
| `ecl-and-desc-40` | include SCT [constraint = << 404684003 AND << 404684003 AND << 40468400… (675 chars)] (count=10) | 168 | 13.4 | 12.53 | 168 / 14.8 | 200/200 | 1.4 / 1.4 | same |
| `ecl-minus-chain-40` | include SCT [constraint = << 404684003 MINUS (<< 118240005 OR << 307824… (665 chars)] (count=10) | 71.0 | 5.5 | 12.94 | 71.0 / 6.6 | 200/200 | 1.4 / 1.4 | same |
| `ver-find-1-c10` | include SCT\|20260701 [concept is-a 404684003] (count=10) | 0.9 | 10.9 | 0.08 | 1.2 / 13.1 | 200/200 | 1.4 / 1.4 | same |
| `ver-find-2-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003] (count=10) | 183 | 78.6 | 2.33 | 225 / 114 | 200/200 | 2.1 / 2.1 | same |
| `ver-find-3-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003] (count=10) | 418 | 79.7 | 5.24 | 461 / 98.3 | 200/200 | 2.1 / 2.1 | same |
| `ver-find-4-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; SCT\|20240201 [concept is-a 404684003] (count=10) | 617 | 83.4 | 7.39 | 673 / 98.7 | 200/200 | 2.1 / 2.1 | same |
| `ver-find-6-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 6 includes in all (count=10) | 1,090 | 77.1 | 14.13 | 1,147 / 83.0 | 422/200 | 0.3 / 2.1 | status,type |
| `ver-find-9-c10` | include SCT\|20260701 [concept is-a 404684003]; SCT\|20250201 [concept is-a 404684003]; SCT\|20240801 [concept is-a 404684003]; … 9 includes in all (count=10) | 1,128 | 82.3 | 13.71 | 1,166 / 82.3 | 422/200 | 0.3 / 2.1 | status,type |
| `ver-dis-1-c10` | include SCT\|20260701 [concept is-a 64572001] (count=10) | 0.9 | 8.3 | 0.11 | 0.9 / 9.2 | 200/200 | 1.5 / 1.5 | same |
| `ver-22298006-1-c10` | include SCT\|20260701 [concept is-a 22298006] (count=10) | 0.5 | 1.2 | 0.39 | 0.5 / 1.5 | 200/200 | 1.6 / 1.6 | same |
| `ver-dis-2-c10` | include SCT\|20260701 [concept is-a 64572001]; SCT\|20250201 [concept is-a 64572001] (count=10) | 117 | 73.6 | 1.59 | 125 / 85.5 | 200/200 | 2.2 / 2.1 | same |
| `ver-22298006-2-c10` | include SCT\|20260701 [concept is-a 22298006]; SCT\|20250201 [concept is-a 22298006] (count=10) | 0.9 | 3.0 | 0.28 | 1.0 / 9.6 | 200/200 | 2.4 / 2.4 | same |
| `ver-dis-4-c10` | include SCT\|20260701 [concept is-a 64572001]; SCT\|20250201 [concept is-a 64572001]; SCT\|20240801 [concept is-a 64572001]; SCT\|20240201 [concept is-a 64572001] (count=10) | 446 | 71.3 | 6.26 | 479 / 81.4 | 200/200 | 2.2 / 2.1 | same |
| `ver-22298006-4-c10` | include SCT\|20260701 [concept is-a 22298006]; SCT\|20250201 [concept is-a 22298006]; SCT\|20240801 [concept is-a 22298006]; SCT\|20240201 [concept is-a 22298006] (count=10) | 1.2 | 4.7 | 0.25 | 1.4 / 19.5 | 200/200 | 2.7 / 2.7 | same |
| `refine-site-lung` | include SCT [constraint = < 404684003 : 363698007 = << 39057004] (count=10) | 1.9 | 1.3 | 1.45 | 2.0 / 7.0 | 200/200 | 1.5 / 1.5 | same |
| `refine-site-any-dis` | include SCT [constraint = < 64572001 : 363698007 = *] (count=10) | 96.4 | 5.1 | 18.81 | 97.3 / 6.4 | 200/200 | 1.5 / 1.4 | same |
| `refine-site-any-find` | include SCT [constraint = < 404684003 : 363698007 = *] (count=10) | 112 | 6.0 | 18.63 | 113 / 6.5 | 200/200 | 1.4 / 1.4 | same |
| `refine-site-any-root` | include SCT [constraint = < 138875005 : 363698007 = *] (count=10) | 116 | 6.1 | 18.85 | 116 / 7.4 | 200/200 | 1.4 / 1.4 | same |
| `refine-morph-any` | include SCT [constraint = < 404684003 : 116676008 = *] (count=10) | 84.2 | 4.8 | 17.73 | 84.2 / 5.2 | 200/200 | 1.5 / 1.5 | same |
| `refine-two-attrs-dis` | include SCT [constraint = < 64572001 : { 363698007 = *, 116676008 = * }] (count=10) | 225 | 7.0 | 31.99 | 231 / 12.4 | 200/500 | 1.5 / 0.3 | status,type |
| `refine-two-attrs-ungrouped` | include SCT [constraint = < 404684003 : 363698007 = *, 116676008 = *] (count=10) | 144 | 4.7 | 30.57 | 144 / 5.3 | 200/200 | 1.5 / 1.5 | same |
| `refine-group-site-lung` | include SCT [constraint = < 404684003 : { 363698007 = << 39057004 }] (count=10) | 2.8 | 1.2 | 2.33 | 2.8 / 2.4 | 200/200 | 1.5 / 1.5 | same |
| `filters-isa-1` | include SCT [concept is-a 404684003] (count=10) | 0.7 | 12.5 | 0.06 | 0.8 / 12.5 | 200/200 | 1.4 / 1.4 | same |
| `filters-isa-2` | include SCT [concept is-a 404684003] [concept is-a 64572001] (count=10) | 9.6 | 6.5 | 1.49 | 9.6 / 6.9 | 200/200 | 1.5 / 1.5 | same |
| `filters-isa-3` | include SCT [concept is-a 404684003] [concept is-a 64572001] [concept is-a 128139000] (count=10) | 2.4 | 1.7 | 1.41 | 2.4 / 2.0 | 200/200 | 1.4 / 1.4 | same |
| `filters-isa-4` | include SCT [concept is-a 404684003] [concept is-a 64572001] [concept is-a 128139000] [concept is-a 609623002] (count=10) | 1.1 | 1.1 | 1.03 | 1.1 / 1.3 | 200/200 | 1.4 / 1.4 | same |
| `filters-isa-6` | include SCT [concept is-a 404684003] [concept is-a 64572001] [concept is-a 128139000] [concept is-a 609623002] [concept is-a 414029004] [concept is-a 414916001] (count=10) | 0.5 | 0.9 | 0.52 | 0.5 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xc-root-exclude-110-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 110 includes in all (count=10) | 17.5 | 23.4 | 0.75 | 26.3 / 58.9 | 200/200 | 1.4 / 1.4 | same |
| `xc-root-exclude-125-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 125 includes in all (count=10) | 15.7 | 23.7 | 0.66 | 16.3 / 29.3 | 200/200 | 1.4 / 1.4 | same |
| `xc-root-exclude-150-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=10) | 30,001 | 25.1 | 1195.30 | 30,001 / 118 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-175-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 175 includes in all (count=10) | 30,002 | 33.2 | 902.36 | 30,002 / 46.7 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-200-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 200 includes in all (count=10) | 30,001 | 26.8 | 1118.46 | 30,001 / 36.4 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-225-isa` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 225 includes in all (count=10) | 30,001 | 29.0 | 1035.63 | 30,001 / 29.0 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-250-isa-deep` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 9977002]; SCT [concept is-a 9979004]; SCT [concept is-a 9982009]; … 250 includes in all (count=10) | 30,001 | 55.4 | 541.17 | 30,002 / 61.0 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-root-exclude-250-code-includes` | include SCT [concept is-a 138875005] — exclude SCT 1 codes ×250 (count=10) | 30,001 | 285 | 105.22 | 30,001 / 285 | 503/200 | 0.3 / 1.4 | status,type |
| `xc-find-exclude-250-isa` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 383 | 8.8 | 43.30 | 543 / 18.6 | 200/200 | 0.5 / 0.5 | same |
| `xc-dis-exclude-250-isa` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=10) | 275 | 9.2 | 29.84 | 292 / 64.2 | 200/200 | 0.5 / 0.5 | same |
| `xc-root-exclude-150-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 150 includes in all (count=0) | 30,001 | 34.4 | 870.93 | 30,001 / 34.4 | 503/200 | 0.3 / 0.5 | status,type |
| `xc-root-exclude-250-isa-c0` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 404684003]; SCT [concept is-a 122003]; SCT [concept is-a 127009]; … 250 includes in all (count=0) | 30,002 | 31.8 | 943.79 | 30,002 / 31.8 | 503/200 | 0.3 / 0.5 | status,type |
| `xc-lnc-exclude-250-codes` | include LOINC — exclude LOINC 1 codes ×250 (count=10) | 23,072 | 160 | 144.30 | 23,092 / 201 | 200/200 | 1.2 / 1.2 | same |
| `xs-self-exclude-isa-22298006` | include SCT [concept is-a 22298006] — exclude SCT [concept is-a 22298006] (count=10) | 0.6 | 1.1 | 0.56 | 0.6 / 1.8 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-272379006` | include SCT [concept is-a 272379006] — exclude SCT [concept is-a 272379006] (count=10) | 0.6 | 0.8 | 0.70 | 0.6 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-363787002` | include SCT [concept is-a 363787002] — exclude SCT [concept is-a 363787002] (count=10) | 0.7 | 0.9 | 0.83 | 0.7 / 1.1 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-373873005` | include SCT [concept is-a 373873005] — exclude SCT [concept is-a 373873005] (count=10) | 1.1 | 0.8 | 1.37 | 1.4 / 1.3 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-105590001` | include SCT [concept is-a 105590001] — exclude SCT [concept is-a 105590001] (count=10) | 1.2 | 0.9 | 1.35 | 1.2 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-123037004` | include SCT [concept is-a 123037004] — exclude SCT [concept is-a 123037004] (count=10) | 1.6 | 0.8 | 1.96 | 1.8 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-71388002` | include SCT [concept is-a 71388002] — exclude SCT [concept is-a 71388002] (count=10) | 2.1 | 0.8 | 2.53 | 2.1 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-64572001` | include SCT [concept is-a 64572001] — exclude SCT [concept is-a 64572001] (count=10) | 3.2 | 0.9 | 3.65 | 4.6 / 1.2 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-404684003` | include SCT [concept is-a 404684003] — exclude SCT [concept is-a 404684003] (count=10) | 4.6 | 0.8 | 5.52 | 6.6 / 1.0 | 200/200 | 0.5 / 0.5 | same |
| `xs-self-exclude-isa-138875005` | include SCT [concept is-a 138875005] — exclude SCT [concept is-a 138875005] (count=10) | 17.1 | 0.8 | 20.31 | 17.1 / 1.2 | 200/200 | 0.5 / 0.5 | same |
| `xi-root-exclude-imported-272379006` | include SCT [concept is-a 138875005] — exclude vs:x272379006 (count=10, 1 tx-resource value sets) | 2,634 | 146 | 18.02 | 2,660 / 332 | 200/200 | 1.5 / 1.5 | same |
| `xi-import-272379006` | include vs:x272379006 (count=10, 1 tx-resource value sets) | 4.6 | 36.0 | 0.13 | 4.6 / 56.9 | 200/200 | 1.4 / 1.4 | same |
| `xi-root-exclude-imported-373873005` | include SCT [concept is-a 138875005] — exclude vs:x373873005 (count=10, 1 tx-resource value sets) | 2,635 | 435 | 6.06 | 2,636 / 726 | 200/200 | 1.5 / 1.5 | same |
| `xi-import-373873005` | include vs:x373873005 (count=10, 1 tx-resource value sets) | 36.3 | 284 | 0.13 | 36.3 / 330 | 200/200 | 1.5 / 1.5 | same |
| `xi-root-exclude-imported-71388002` | include SCT [concept is-a 138875005] — exclude vs:x71388002 (count=10, 1 tx-resource value sets) | 2,641 | 816 | 3.24 | 2,641 / 872 | 200/200 | 1.5 / 1.5 | same |
| `xi-import-71388002` | include vs:x71388002 (count=10, 1 tx-resource value sets) | 101 | 660 | 0.15 | 123 / 722 | 200/200 | 1.6 / 1.6 | same |
| `xi-root-exclude-imported-64572001` | include SCT [concept is-a 138875005] — exclude vs:x64572001 (count=10, 1 tx-resource value sets) | 2,620 | 1,350 | 1.94 | 2,620 / 1,505 | 200/200 | 1.5 / 1.5 | same |
| `xi-import-64572001` | include vs:x64572001 (count=10, 1 tx-resource value sets) | 167 | 989 | 0.17 | 167 / 1,018 | 200/200 | 1.4 / 1.4 | same |
| `bi-chain-toobig-1` | include vs:big0 (count=10, 1 tx-resource value sets) | 0.7 | 716 | 0.00 | 10.5 / 915 | 422/422 | 0.4 / 0.7 | oo-text |
| `bi-chain-toobig-4` | include vs:big3 (count=10, 4 tx-resource value sets) | 0.7 | 713 | 0.00 | 1.2 / 789 | 422/422 | 0.4 / 1.0 | oo-text |
| `bi-chain-toobig-16` | include vs:big15 (count=10, 16 tx-resource value sets) | 971 | 726 | 1.34 | 971 / 747 | 422/422 | 0.4 / 2.3 | oo-text |
| `bi-chain-toobig-32` | include vs:big31 (count=10, 32 tx-resource value sets) | 30,001 | 733 | 40.95 | 30,001 / 746 | 503/422 | 0.3 / 4.0 | status |
| `bi-chain-toobig-64` | include vs:big63 (count=10, 64 tx-resource value sets) | 30,001 | 724 | 41.42 | 30,001 / 846 | 503/422 | 0.3 / 7.5 | status |
| `tc-find-count20000` | include SCT [concept is-a 404684003] (count=20000) | 11.3 | 131 | 0.09 | 12.8 / 172 | 422/422 | 0.4 / 0.5 | oo-text |
| `tc-find-nocount` | include SCT [concept is-a 404684003] | 10.7 | 218 | 0.05 | 10.7 / 279 | 422/422 | 0.4 / 0.5 | oo-text |
| `tc-lnc-nocount` | include LOINC | 0.5 | 18.3 | 0.03 | 0.5 / 25.3 | 422/422 | 0.4 / 0.6 | oo-text |
| `tc-rx-nocount` | include RxNorm | 2.7 | 16.1 | 0.17 | 3.0 / 24.4 | 422/422 | 0.4 / 0.6 | oo-text |
| `tc-dis-threshold-100k` | include SCT [concept is-a 64572001] (count=100000, X-Too-Costly-Threshold: 100000) | 415 | 1,454 | 0.29 | 469 / 1,573 | 200/200 | 9,552.1 / 9,552.1 | same |
| `tc-find-threshold-100k-c100k` | include SCT [concept is-a 404684003] (count=100000, X-Too-Costly-Threshold: 100000) | 443 | 1,749 | 0.25 | 462 / 1,888 | 200/200 | 9,821.8 / 9,821.7 | same |
| `tc-desig-find-c10000` | include SCT [concept is-a 404684003] (count=10000, includeDesignations=True) | 175 | 260 | 0.67 | 179 / 329 | 200/200 | 4,321.6 / 4,321.6 | same |
| `tc-props-find-c10000` | include SCT [concept is-a 404684003] (count=10000, property=*) | 1,118 | 1,554 | 0.72 | 1,197 / 1,654 | 200/200 | 22,794.7 / 22,794.6 | same |
| `tc-lnc-desig-c10000` | include LOINC (count=10000, includeDesignations=True) | 309 | 401 | 0.77 | 321 / 474 | 200/200 | 9,476.8 / 9,476.8 | same |
| `mx-sct-root-o1M` | include SCT [concept is-a 138875005] (count=10, offset=1000000) | 1.0 | 31.4 | 0.03 | 1.0 / 32.7 | 200/200 | 0.6 / 0.6 | same |
| `mx-lnc-text-a-o50000` | include LOINC (count=1, offset=50000, filter=a) | 46.7 | 297 | 0.16 | 52.5 / 339 | 200/200 | 0.4 / 0.4 | same |
| `mx-sct-text-a-o8000` | include SCT (count=1, offset=8000, filter=a) | 10.1 | 89.8 | 0.11 | 11.7 / 112 | 200/200 | 0.7 / 0.7 | same |
| `mx-lnc-usesupplement-uz` | include LOINC\|2.82 [CLASS = CHEM] (count=1000, useSupplement=https://terminology.dhp.uz/fhir/CodeSystem/lo… (67 chars), displayLanguage=uz) | 54.0 | 37.5 | 1.44 | 61.0 / 59.2 | 200/200 | 139.7 / 139.7 | same |
