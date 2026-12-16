# tinygit in the browser

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo build --locked --release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir pkg target/wasm32-unknown-unknown/release/tinygit_wasm.wasm
```

Serve this directory over HTTPS or localhost. Pass the OPFS directory containing `.git`:

```js
import { openOpfsRepository } from "./opfs.js";

const root = await navigator.storage.getDirectory();
const repo = await openOpfsRepository(await root.getDirectoryHandle("repo"));
const hash = await repo.writeBlob(new Uint8Array([0, 1, 255]));
const { bytes } = await repo.rawObject(hash);
```

Writes use Web Locks to coordinate tinygit callers on the same origin.

`head()` and `object(hash)` return parsed objects. Opaque fields such as tree names
and commit messages are `Uint8Array`s.

Reads cover loose objects and indexed packs up to 64 MiB. Reopen after a repack.

`stageFile(pathBytes, bytes, mode)` stages one file without touching the working
tree. Use mode `0o100644` or `0o100755`. Writes require OPFS file `move()` support.

```js
await repo.commit("message", {
  author: "Alex <alex@example.com> 1000000000 +0000",
  expectedHead: null, // or the current commit ID
});
```

Browser writes support a SHA-1 repository and a v2 index without extensions or
conflicts. The write lock coordinates callers of this module, not other Git clients.

For the browser test, install Playwright and Chromium, serve the repository root
with `python3 -m http.server 9876`, then run `node wasm/test.mjs`.
