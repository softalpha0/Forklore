# Try the demo

The data is from [a real run](https://github.com/softalpha0/Forklore/actions/runs/52418900444): a test app that writes the log of a small shop, on 13 virtax machines on a GitHub runner.

- **Only look:** download [`forklore.html`](forklore.html) ("Download raw file") and double-click it. Nothing to install.
- **Use the commands:** they need Linux (on Windows, WSL), [Rust](https://rustup.rs) and a C compiler. Run them in the repository's main folder.

## 1. Build it

```bash
cargo build --release --locked -p forklore
```

## 2. See which machine came from which

```bash
./target/release/forklore tree --store demo/recorded.db
```

```
mch_71b5bbf178ad080409f6  shop  50 lines, 50 delivered by a copy
├─ mch_0189be9e3924681fcf34  web-4  15 lines, 5 undone  (rolled back, goes on as mch_2ce494078bd49821a536)
│  └─ mch_2ce494078bd49821a536  web-4-back  8 lines
├─ mch_08cab213f1782ab18947  web-7  10 lines
├─ mch_0b4ae446d7ad1775216b  web-6  10 lines
├─ mch_1168d9aa38df0ae6b0ef  web-8  10 lines
├─ mch_6f2587fc500f15ecffff  web-1  15 lines
│  └─ mch_1abd71c94b503247b8ba  web-1-a  10 lines
├─ mch_792369616ec37c9cfb4d  web-3  20 lines
│  └─ mch_cdefd55392bf084d7864  web-3-a  10 lines, 10 uncertain
├─ mch_ac415f83c79714f2cfe2  web-2  25 lines, 15 undone  (rolled back to pnt_11700b202ede0339695f, goes on as mch_fadfa56790f19f5ae991)
│  └─ mch_fadfa56790f19f5ae991  web-2-back  12 lines
└─ mch_aecd5bd6a74d61e23004  web-5  10 lines
```

`shop` was removed before it could send anything. Its copies delivered its 50 lines, and each is stored once. `web-2` and `web-4` were rolled back.

## 3. See what a rollback undid

```bash
./target/release/forklore logs web-2 --store demo/recorded.db
```

```
...
2026-12-29T00:52:03.325Z  web-2  stdout  order 1055 paid by card
2026-12-29T00:52:03.325Z  web-2  stdout  order 1063 placed: 2 items, 42.47 EUR
2026-12-29T00:52:04.396Z  web-2  stdout  order 1064 placed: 4 items, 9.62 EUR  [undone]
2026-12-29T00:52:04.396Z  web-2  stdout  order 1051 paid by card  [undone]
2026-12-29T00:52:04.396Z  web-2  stdout  order 1065 placed: 4 items, 74.31 EUR  [undone]
...
```

The machine that went on in its place has the same past, and none of the undone lines:

```bash
./target/release/forklore logs web-2-back --store demo/recorded.db
```

```
...
2026-12-29T00:52:03.325Z  web-2  stdout  order 1055 paid by card  [inherited]
2026-12-29T00:52:03.325Z  web-2  stdout  order 1063 placed: 2 items, 42.47 EUR  [inherited]
2026-12-29T00:52:15.008Z  web-2-back  stdout  order 1064 placed: 4 items, 9.62 EUR
2026-12-29T00:52:15.009Z  web-2-back  stdout  order 1051 paid by card
2026-12-29T00:52:15.009Z  web-2-back  stdout  order 1065 placed: 4 items, 74.31 EUR
...
```

## 4. See lines that are in doubt

`web-3` was copied while its agent had not read the last 10 lines yet. Both machines have them, so the copy's are marked.

```bash
./target/release/forklore logs web-3-a --store demo/recorded.db
```

```
...
2026-12-29T00:52:03.382Z  web-3  stdout  order 1063 placed: 2 items, 42.47 EUR  [inherited]
2026-12-29T00:52:15.818Z  web-3-a  stdout  order 1064 placed: 4 items, 9.62 EUR  [uncertain: may have been written before the copy]
2026-12-29T00:52:15.818Z  web-3-a  stdout  order 1051 paid by card  [uncertain: may have been written before the copy]
...
```

## 5. Check every hash and every parent

```bash
./target/release/forklore check --store demo/recorded.db
```

```
ok: 205 records, 205 lines, 0 proven repeats shown once, 10 uncertain
```

## 6. Open the page

```bash
./target/release/forklore page --store demo/recorded.db
```

Then open <http://127.0.0.1:8080> in a browser. Ctrl-C ends it.

## 7. Change something, on a copy

```bash
cp demo/recorded.db mine.db
```

Take the mark back, and `web-2` has no undone lines any more:

```bash
./target/release/forklore undone web-2 --by web-2-back --not --store mine.db
```

```
What mch_ac415f83c79714f2cfe2 wrote is not undone any more.
```

```bash
./target/release/forklore tree --store mine.db | grep web-2
```

```
├─ mch_ac415f83c79714f2cfe2  web-2  25 lines
│  └─ mch_fadfa56790f19f5ae991  web-2-back  12 lines
```

Put it on again:

```bash
./target/release/forklore undone web-2 --by web-2-back --store mine.db
```

```
mch_fadfa56790f19f5ae991 goes on in the place of mch_ac415f83c79714f2cfe2. What only the old one wrote is marked as undone.
```

`tree`, `logs` and `check` also take `--json`. `logs --all` shows every line of every machine.
