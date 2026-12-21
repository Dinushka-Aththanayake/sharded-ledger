# Bug diary

One entry per bug found by a test, the simulator or review. Claude drafts the entry;
the **Lesson** line is written by me, in my own words.

Template:

```
## YYYY-MM-DD — short title
- Symptom:
- Seed / regression file:
- Root cause:
- Fix:
- Lesson:
```

<!-- entries go below, newest first -->

## 2026-12-21 — property-test generator spent most cases on rejections
- Symptom: the outcome-count check passed, but the counts were lopsided:
  56% KeyConflict and 3.6% Applied (keys drawn from 0..40); after fixing keys,
  50% UnknownAccount and 5.9% Applied (ids drawn uniformly from 0..=6).
  Long histories almost never moved money, so the interesting states were
  rarely reached.
- Seed / regression file: none (test-quality bug, no failing case);
  `every_outcome_path_is_exercised` with `--nocapture` shows the counts.
- Root cause: "small random range" for keys and ids. With 200 transfers and
  40 keys, almost every transfer after the 40th reuses a key; with 2 accounts
  and 7 possible ids, both ids are real only 8% of the time.
- Fix: keys are fresh by default with an explicit "reuse an earlier key" choice
  (1 in 7); ids are a real account 90% of the time and an always-unknown id 10%.
  Now Applied 16.0%, each rejection reason 13.7–24.7%, near-u64::MAX
  receiver 43 hits (counts in test-results/2026-12-21-step-1.md).
- Lesson:
