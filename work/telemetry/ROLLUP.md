# Development record: rollup

Not for workers: no view, skill prompt or `work.py next` reads this, and no metric here is a target.

DEFINITIONS.md sha256 `ee0525db5ff09afe9f0b1509cb0d22162b795f2beae153cf859a98b999f86720` · report date 2026-12-31 · HEAD `82a0759d0` · prices `prices-2026-09-28`. Every figure is observational; costs are API-equivalent (subscription). Percentiles are by nearest rank; times are UTC.

Inputs: 2785 live events, 705 backfill events (tabled apart), 0 invalid event rows skipped, 0 harvested call rows.

## All merged items

| Metric | Value | Coverage |
|---|---|---|
| Merged items | 856 | |
| Attempts (1 / 2 / 3+; mean) | 380 / 6 / 4; 1.04 | 390 of 856 merged items (46%) |
| First-try merges | 169/182 (93%) | 182 of 856 merged items (21%) |
| Claim-to-merge hours (median / p90) | 7.82 / 55.03 | 390 of 856 merged items (46%) |
| Conflict rate (abandoned over a conflict: 2) | 76/789 (10%) | 789 of 856 merged items (92%) |
| Post-merge verify failures | 2/230 (1%) | 230 of 856 merged items (27%) |
| Escapes (248 pending) | 1/608 (0%) | 608 of 856 merged items (71%) |
| Interventions per item (items with one) | 0.03 (6/317 (2%)) | 317 of 856 merged items (37%) |
| Unassisted merge share | 311/317 (98%) | 317 of 856 merged items (37%) |
| Cost per merged item, USD (median / p90; total) | – / –; 0 | 0 of 856 merged items (0%) |
| Orchestration overhead, USD (per merged item) | 0 (0.00) | 0 unjoined call rows |

## By day of first merge

| Group | Merged | First-try | Claim→merge h (median) | Cost USD (median) | Coverage (first-try) |
|---|---|---|---|---|---|
| 2026-09-29 | 7 | 0/0 | – | – | 0 of 7 merged items (0%) |
| 2026-09-30 | 7 | 0/0 | – | – | 0 of 7 merged items (0%) |
| 2026-10-01 | 18 | 0/0 | 3.67 | – | 0 of 18 merged items (0%) |
| 2026-10-02 | 17 | 6/9 (67%) | 3.73 | – | 9 of 17 merged items (53%) |
| 2026-10-04 | 1 | 0/0 | 0.56 | – | 0 of 1 merged items (0%) |
| 2026-10-15 | 1 | 1/1 (100%) | 6.64 | – | 1 of 1 merged items (100%) |
| 2026-10-16 | 29 | 26/27 (96%) | 7.82 | – | 27 of 29 merged items (93%) |
| 2026-10-17 | 58 | 57/58 (98%) | 4.96 | – | 58 of 58 merged items (100%) |
| 2026-10-19 | 11 | 8/10 (80%) | 15.91 | – | 10 of 11 merged items (91%) |
| 2026-10-20 | 2 | 2/2 (100%) | 27.53 | – | 2 of 2 merged items (100%) |
| 2026-10-21 | 8 | 7/8 (88%) | 3.96 | – | 8 of 8 merged items (100%) |
| 2026-10-26 | 24 | 14/14 (100%) | 5.66 | – | 14 of 24 merged items (58%) |
| 2026-10-27 | 26 | 19/19 (100%) | 3.02 | – | 19 of 26 merged items (73%) |
| 2026-10-28 | 4 | 1/4 (25%) | 29.80 | – | 4 of 4 merged items (100%) |
| 2026-11-12 | 42 | 21/21 (100%) | 1.04 | – | 21 of 42 merged items (50%) |
| 2026-11-13 | 11 | 4/4 (100%) | 0.90 | – | 4 of 11 merged items (36%) |
| 2026-11-18 | 2 | 2/2 (100%) | 64.35 | – | 2 of 2 merged items (100%) |
| 2026-11-19 | 16 | 1/3 (33%) | 0.86 | – | 3 of 16 merged items (19%) |
| 2026-11-22 | 2 | 0/0 | – | – | 0 of 2 merged items (0%) |
| 2026-12-07 | 2 | 0/0 | – | – | 0 of 2 merged items (0%) |
| 2026-12-11 | 163 | 0/0 | 51.92 | – | 0 of 163 merged items (0%) |
| 2026-12-17 | 157 | 0/0 | 28.19 | – | 0 of 157 merged items (0%) |
| 2026-12-18 | 3 | 0/0 | – | – | 0 of 3 merged items (0%) |
| 2026-12-28 | 88 | 0/0 | 137.77 | – | 0 of 88 merged items (0%) |
| 2026-12-29 | 44 | 0/0 | 2120.59 | – | 0 of 44 merged items (0%) |
| 2026-12-30 | 83 | 0/0 | 3.21 | – | 0 of 83 merged items (0%) |
| 2026-12-31 | 30 | 0/0 | – | – | 0 of 30 merged items (0%) |


## By executor

| Group | Merged | First-try | Claim→merge h (median) | Cost USD (median) | Coverage (first-try) |
|---|---|---|---|---|---|
| claude-agent | 659 | 169/182 (93%) | 7.82 | – | 182 of 659 merged items (28%) |
| claude-session | 8 | 0/0 | – | – | 0 of 8 merged items (0%) |
| unknown | 189 | 0/0 | 3.69 | – | 0 of 189 merged items (0%) |


## By kind × size

| Group | Merged | First-try | Claim→merge h (median) | Cost USD (median) | Coverage (first-try) |
|---|---|---|---|---|---|
| bug × ? | 5 | 0/0 | 1062.13 | – | 0 of 5 merged items (0%) |
| bug × L | 1 | 0/0 | 2.30 | – | 0 of 1 merged items (0%) |
| bug × M | 82 | 18/20 (90%) | 4.96 | – | 20 of 82 merged items (24%) |
| bug × S | 289 | 59/61 (97%) | 5.66 | – | 61 of 289 merged items (21%) |
| decision × S | 1 | 0/0 | – | – | 0 of 1 merged items (0%) |
| finding × ? | 2 | 0/0 | 3.69 | – | 0 of 2 merged items (0%) |
| finding × L | 22 | 1/1 (100%) | 28.20 | – | 1 of 22 merged items (5%) |
| finding × M | 80 | 2/2 (100%) | 28.20 | – | 2 of 80 merged items (2%) |
| finding × S | 128 | 2/3 (67%) | 28.20 | – | 3 of 128 merged items (2%) |
| gap × ? | 3 | 0/0 | – | – | 0 of 3 merged items (0%) |
| gap × L | 18 | 7/10 (70%) | 3.73 | – | 10 of 18 merged items (56%) |
| gap × M | 85 | 30/31 (97%) | 4.48 | – | 31 of 85 merged items (36%) |
| gap × S | 128 | 46/50 (92%) | 4.98 | – | 50 of 128 merged items (39%) |
| question × ? | 2 | 0/0 | – | – | 0 of 2 merged items (0%) |
| question × L | 1 | 0/0 | – | – | 0 of 1 merged items (0%) |
| question × S | 5 | 2/2 (100%) | 15.91 | – | 2 of 5 merged items (40%) |
| regression × ? | 1 | 1/1 (100%) | 1.03 | – | 1 of 1 merged items (100%) |
| regression × S | 1 | 1/1 (100%) | 6.64 | – | 1 of 1 merged items (100%) |
| spec × M | 1 | 0/0 | 3.20 | – | 0 of 1 merged items (0%) |
| spec × S | 1 | 0/0 | 7.82 | – | 0 of 1 merged items (0%) |


## By lane

| Group | Merged | First-try | Claim→merge h (median) | Cost USD (median) | Coverage (first-try) |
|---|---|---|---|---|---|
| bench | 41 | 34/38 (89%) | 4.97 | – | 38 of 41 merged items (93%) |
| docs | 46 | 9/9 (100%) | 7.82 | – | 9 of 46 merged items (20%) |
| frontend | 4 | 4/4 (100%) | 3.60 | – | 4 of 4 merged items (100%) |
| none | 506 | 63/67 (94%) | 8.78 | – | 67 of 506 merged items (13%) |
| paper | 10 | 5/6 (83%) | 6.40 | – | 6 of 10 merged items (60%) |
| rust-cold | 115 | 29/30 (97%) | 4.97 | – | 30 of 115 merged items (26%) |
| rust-hot | 125 | 22/25 (88%) | 8.25 | – | 25 of 125 merged items (20%) |
| tracker | 9 | 3/3 (100%) | 7.82 | – | 3 of 9 merged items (33%) |


## Coverage

Items closed done without a merge (not counted): 1182 (bug-009c0e, bug-012303, bug-017c2d, bug-019f02, bug-02d5ad, bug-02e264, bug-0320da, bug-045773, bug-0522e8, bug-053644, bug-056b40, bug-05a434, bug-05d1ac, bug-06ac5f, bug-06bd18, bug-06e2d1, bug-07bc75, bug-082810, bug-08d912, bug-09690f, bug-09e21e, bug-09fac4, bug-0a1729, bug-0a7ec1, bug-0a934f, bug-0b668a, bug-0b7695, bug-0b7c81, bug-0b997a, bug-0bc2b4, bug-0bc728, bug-0c0747, bug-0c7e11, bug-0c7f25, bug-0d9ac4, bug-0e0dd9, bug-0eb8e2, bug-0f30c7, bug-0f8948, bug-0fe64a, …).

Items merged outside the skills (no claim event): gap-8d2c79, gap-d1d92c, gap-96f7ed, gap-60654d, bug-31438d, bug-35379d, gap-8cb382, bug-62e3f4, bug-0ba3d9, bug-633b68, gap-0f3980, bug-779ae7, bug-ba8d42, gap-751ac9, bug-dfb28f, bug-8a78e1, bug-8417d9, bug-9bffe2, bug-2a2f63, bug-ea7723, bug-bb3262, bug-fa1537, gap-3aa9cb, gap-9eebcb, bug-35c901, q-1faa0c, dec-1089ec, gap-231407, q-46a488, bug-a804b1, bug-f090fc, find-2b34c8, gap-959a7c, gap-ac398f, gap-56f761, gap-20301d, bug-374384, bug-e33b7e, bug-bce0ed, gap-b856d3, gap-d91691, bug-693bb3, bug-f6cd5a, gap-326182, bug-df0e79, bug-50eefa, bug-33f5a6, bug-aa93e9, bug-187c5c, bug-6ebc03, bug-4e89b8, bug-0a5417, bug-173a60, bug-1bbe2b, gap-708931, gap-a5b2e8, gap-acfe4b, gap-29c1e8, gap-f8c57a, gap-c1726f, bug-3e04a6, bug-58a1d6, bug-35c1f3, bug-b6d5cb, bug-f8c943, bug-b364d9, bug-044a2d, bug-19af94, bug-eab239, bug-996dc9, bug-9fbed1, bug-b589fe, bug-13bbe9, bug-62b77a, bug-623001, bug-7d13f0, bug-4debc8, bug-eeadbb, bug-c6f163, bug-215cc5, bug-7a89a9, bug-7139cc, bug-e7dd35, find-0d4b9c, find-91587a, find-e6dfd8, gap-3c0235, q-d5b61d, bug-2b0db2, bug-3e0482, bug-ae2a69, find-94b2e5, find-b8bbec, find-d03fcd, find-e6f156, bug-55c9fb, bug-c206ec, find-3cf07e, find-3ff068, find-7356b9, find-7d94a4, gap-de7b81, bug-2e0001, bug-6065db, bug-96b6d9, bug-c08045, find-5829f0, find-5bff13, find-7242cd, find-f388cc, find-059540, find-485382, find-9e9448, gap-2c1b76, gap-38e879, gap-814eb8, gap-fd6772, bug-dde014, find-340add, find-d8f350, find-d9c4ee, find-f5669e, gap-9920c6, gap-ae2586, bug-3413ba, bug-83f399, find-23ee33, find-38dbd8, gap-2339aa, gap-81829b, gap-90a7b3, gap-f33b7c, bug-a5cc52, bug-bf7bb8, find-7574ec, find-7d9c32, find-cd9cad, find-f8889a, bug-24cffc, bug-fce0a7, find-550a18, find-735c4a, find-a403de, find-b7ad0e, find-bd233f, find-d23ce7, bug-7e2251, find-2ebc2a, find-5cea0b, find-abe4be, find-b2f845, find-b9d5b4, gap-da31f2, bug-0726e2, bug-1cc02c, bug-89117a, bug-af1ec3, find-0a8cdb, find-9aab6f, find-a47aa6, bug-81bde3, bug-f72838, find-197a61, find-7d4430, find-b6a2af, find-e9f4da, find-f7160c, bug-8bc0c6, bug-dcf7c9, find-22b431, find-59b056, find-5d0c21, find-96f789, find-b02607, gap-930a59, bug-197e33, find-3f4a85, find-5b7e3c, find-c9245c, find-f233b3, find-f7a624, gap-d4da60, bug-7607f7, bug-d2a366, find-41ffdc, find-715782, find-7c58e4, find-83adbb, find-8b5295, bug-0967f3, bug-0b3a23, bug-8b2e10, bug-af9e4d, find-277ced, find-2cc291, find-5ea0aa, find-f00f63, bug-b9c232, bug-bd4039, bug-c973f7, find-4cc978, find-7600ab, find-b43521, bug-4cde49, bug-cdf0a9, bug-d1dab4, bug-d93649, find-17a9b7, find-2acc74, find-f4155c, bug-1861d8, bug-47539e, bug-562507, bug-6c6119, bug-81b194, bug-f1d954, find-a47479, bug-a35713, bug-ffb037, gap-3eef6b, gap-5267da, gap-85e8c8, gap-9f073f, gap-cd1e2d, gap-f33a95, bug-fff436, find-02e52c, find-0c68be, find-111022, gap-0a6ae5, gap-9c8e11, gap-cd31fe, bug-71990f, bug-74d8bd, gap-02ec9c, gap-03cab6, gap-48a705, gap-d2abae, gap-d4c763, gap-4f26d6, gap-9ef2f1, gap-c4906e, gap-2bdfb0, bug-be0959, bug-f0091d, bug-6e20c3, gap-b24026, bug-0b7201, bug-cb97e2, bug-e59c3d, gap-092d24, find-cd3998, find-60e0c6, bug-118d35, bug-acfa17, bug-db046a, gap-ba49ce, bug-343df3, bug-4026d8, bug-95c38a, bug-a49f41, bug-1295b1, bug-1c8d6f, bug-4e71c7, bug-6c84f4, bug-751680, bug-d1b16d, bug-fce8cc, gap-483c41, bug-0fc2bb, bug-3a9c64, bug-7ae4af, bug-96c2df, bug-c08a48, bug-eb3553, gap-721364, gap-ad42f5, bug-11d0a6, bug-6f2358, bug-f1c67a, bug-0fe2cf, bug-444a34, bug-50a268, bug-acba66, gap-574794, gap-6918e1, gap-ae7243, bug-0c368f, bug-6811e4, bug-69cbbe, bug-9e4ab2, bug-adf799, bug-e0eab7, find-479221, gap-fa11c4, bug-568f22, bug-673783, bug-7256b9, bug-a4b5bd, bug-b41bbd, gap-6199dd, gap-67db90, bug-06615a, bug-16780d, bug-219ca7, bug-4d81e5, bug-7280ac, bug-9518a1, bug-e802ad, bug-f61fca, bug-390c5c, bug-50c19a, bug-58ec32, bug-6e4288, bug-cc81ce, find-026e25, find-282cdc, gap-027d52, find-3c51bd, find-8208c3, find-82e2ad, find-8d52be, find-94985d, find-b67883, find-fded71, find-02f4fc, find-04fdcb, find-1fd602, find-7c1f19, find-8ce846, find-bc8c2f, find-eaee09, find-f760fe, find-321638, find-4e6496, find-588942, find-ef0c56, gap-c332f6, bug-6a1f05, bug-8793bc, bug-98516c, bug-cc24e9, bug-cf376b, gap-093a02, q-fd3035, bug-2c7ce7, bug-36cceb, bug-6fddf2, bug-a56ba1, bug-c67afc, gap-110202, gap-48fca4, gap-49a306, bug-20a8f2, bug-3d41a9, bug-90043a, bug-9659b7, bug-c0b995, bug-d62cf8, gap-6017c5, gap-9580c8, bug-055ab1, bug-8f1297, bug-a0d05b, bug-b32a26, bug-c5c5c5, bug-f3cbe1, gap-d3a273, bug-232a67, bug-3e387f, bug-7257cb, bug-7e0556, find-cba4a0, find-f05a4f, find-03841b, find-249e03, find-7a7fc2, find-bfb90c, gap-a55376, gap-cd657c, gap-fadf83, find-089c1b, find-29396b, find-57a76c, gap-52df4c, bug-19ced9, find-6dd752, find-761934, find-ef6c6e, gap-de8fdc, bug-0d3c1e, bug-51ed38, bug-88325c, bug-ef9aea, bug-27c6f4, bug-bc3944, bug-d52170, find-3d7c29, find-76241c, find-b32ae0, bug-06faab, bug-166751, bug-4f4f2d, bug-51fc19, bug-ccae47, find-9e9384, bug-77381a, bug-7dc3ef, bug-a40f30, find-158fff, find-ef7325, bug-55f868, find-186205, find-191a3d, find-6c4b9b, find-c893ec, find-07d60f, find-081561, find-444bee, find-532f33, find-a145ad, find-a292dc, bug-025c65, bug-18ad74, bug-c3f07d, bug-fd6ecd, gap-08decf, bug-384c61, bug-4bd529, bug-66b90f, bug-9f2ef7, find-025763, find-41eb5b, bug-8f82f7, bug-d2f44b, find-aa213f, bug-22c5b5, bug-5c77d6, gap-a076c8, gap-d9fc53, bug-09d0f7, bug-551c64, find-17964c, find-3d5bb1, find-4b1245, find-7f9c7d, gap-4c2e56, bug-5919a2, bug-6274fc, bug-de9aa0, find-1a0e9b, find-f00e2a, gap-e35f2b, bug-1f4ca6, bug-ac770a, find-595223, find-958289, find-d93b6c, gap-c14e25, bug-12b511, bug-2f8bf5, bug-d7afee, bug-ed20cf, gap-77d076, bug-57c627, find-351f94.

Items with branch commits that carry no `Executor:` trailer (trail incomplete): gap-8d2c79 (2), gap-d1d92c (2), bug-2a2f63 (1), bug-ea7723 (1), gap-3aa9cb (1), q-1faa0c (2), gap-0d0e81 (3), gap-08120e (1), gap-198c9c (1), gap-46fd19 (1), gap-5ebb4f (1), gap-625195 (1), gap-cb5133 (1), dec-1089ec (1), gap-064c40 (1), gap-ac2611 (1), gap-c06ff3 (1), gap-231407 (38), q-46a488 (38), bug-a804b1 (38), bug-f090fc (38), find-2b34c8 (38), gap-959a7c (38), gap-ac398f (38), gap-dbe8e7 (1), gap-f9fa2c (1), bug-636085 (1), bug-0d0d37 (1), bug-425274 (1), gap-56f761 (3), gap-20301d (2), bug-b7f6a8 (1), bug-2a5566 (2), bug-d0906c (1), bug-bb6b73 (1), bug-2a31bc (1), bug-8d8f98 (2), bug-a66fef (2), find-d05b5e (1), bug-374384 (8), bug-e33b7e (8), bug-bce0ed (8), gap-b856d3 (8), bug-2ad4fa (2), bug-cdd885 (3), gap-d91691 (10), bug-7ecea3 (10), bug-c5f406 (10), gap-744bd0 (10), bug-693bb3 (1), bug-f6cd5a (1), gap-326182 (5), gap-d2ad57 (5), gap-dc24dd (2), gap-1220c5 (5), bug-4fadf8 (3), bug-df0e79 (2), bug-f8655e (2), bug-2f70cd (3), gap-0eb763 (3), gap-8752ce (2), bug-a362b8 (2), bug-808700 (2), gap-cf3940 (2), gap-ea1576 (2), gap-195374 (2), gap-45f6bb (2), gap-2e6afb (2), gap-2c87f0 (2), bug-50eefa (2), bug-399240 (2), gap-7a3f11 (2), gap-c63eb1 (2), gap-60f6b6 (2), bug-33f5a6 (2), bug-aa93e9 (2), bug-187c5c (2), bug-6ebc03 (2), gap-6d2dd2 (2), bug-4e89b8 (2), gap-6c4d24 (3), gap-5043c6 (2), bug-5013e8 (2), bug-649557 (2), bug-81993d (2), bug-517d78 (2), bug-0a5417 (3), gap-385e79 (2), bug-173a60 (2), gap-b67fdd (2), gap-80617f (2), bug-1bbe2b (3), gap-708931 (3), gap-a5b2e8 (2), bug-36ce72 (3), gap-3436e7 (2), gap-acfe4b (3), gap-29c1e8 (3), gap-6774b5 (3), bug-2e5023 (2), bug-62760a (2), gap-f8c57a (3), bug-addd24 (2), gap-c1726f (3), bug-3e04a6 (3), bug-58a1d6 (3), bug-eff5fa (2), bug-35c1f3 (8), bug-b6d5cb (8), bug-f8c943 (8), bug-b364d9 (3), bug-7a62d9 (1), gap-9bfb4e (1), gap-cb1a87 (3), bug-80c642 (2), bug-044a2d (2), bug-19af94 (3), bug-eab239 (4), bug-996dc9 (3), bug-9fbed1 (3), bug-a1c99a (2), bug-8b07e3 (2), gap-407f38 (3), bug-b589fe (3), bug-13bbe9 (2), bug-62b77a (2), bug-623001 (2), bug-7d13f0 (2), bug-4debc8 (3), bug-eeadbb (3), bug-c6f163 (3), bug-215cc5 (3), bug-7a89a9 (3), bug-7139cc (4), bug-e7dd35 (4), bug-c049fb (2), gap-9ef2f1 (2), bug-0b7201 (1), bug-cb97e2 (1).

## Backfill (labelled, not pooled)

Reconstructed once from history (`tools/work_backfill.py`); never mixed into the tables above.

| Executor | Closed items |
|---|---|
| claude-agent | 242 |
| unknown | 172 |
| verification-only | 25 |
| roko-plan | 10 |
| claude-session | 8 |
| human | 6 |

Lane starts from the reflog: 242.

## The switch

The switch point is not fixed: the tracker item "Roko executes work items" is not filed yet.
