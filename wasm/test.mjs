import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmdirSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE ?? "playwright");
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH });

async function addFixture(page, name) {
  const tar = fileURLToPath(new URL(`../tests/fixtures/repos/${name}.tar`, import.meta.url));
  const paths = execFileSync("tar", ["-tf", tar], { encoding: "utf8" }).trim().split("\n");
  const files = paths.filter(path => path.startsWith("./.git/") && !path.endsWith("/"))
    .map(path => [path.slice(2), [...execFileSync("tar", ["-xOf", tar, path])]]);

  await page.evaluate(async ({ name, files }) => {
    const root = await navigator.storage.getDirectory();
    const repo = await root.getDirectoryHandle(name, { create: true });
    for (const [path, data] of files) {
      const parts = path.split("/");
      const name = parts.pop();
      let directory = repo;
      for (const part of parts) directory = await directory.getDirectoryHandle(part, { create: true });
      const file = await directory.getFileHandle(name, { create: true });
      const writer = await file.createWritable();
      await writer.write(Uint8Array.from(data));
      await writer.close();
    }
  }, { name, files });
}

try {
  const page = await browser.newPage();
  await page.goto(process.env.TEST_URL ?? "http://127.0.0.1:9876/wasm/");
  await addFixture(page, "repo-5");
  await addFixture(page, "repo-7");

  const result = await page.evaluate(async () => {
    const { openOpfsRepository } = await import("./opfs.js");
    const root = await navigator.storage.getDirectory();
    const repo = await openOpfsRepository(await root.getDirectoryHandle("repo-5"));
    const { hash, commit } = await repo.head();
    const parent = await repo.object(commit.parents[0]);
    const blob = await repo.writeBlob(Uint8Array.of(0, 1, 255));
    return { hash, parents: commit.parents, parentType: parent.type, blob };
  });
  assert.equal(result.hash, "424c4cc289103566a3286af3d01b30a755f1eeef");
  assert.deepEqual(result.parents, ["babbe85f1e25b2b7d2c4321bc9e278bae96b718b"]);
  assert.equal(result.parentType, "commit");
  assert.equal(result.blob, "494b1410a95b9ef0a980c33411fbf7d564472741");

  await page.reload();
  const persisted = await page.evaluate(async hash => {
    const { openOpfsRepository } = await import("./opfs.js");
    const root = await navigator.storage.getDirectory();
    const repo = await openOpfsRepository(await root.getDirectoryHandle("repo-5"));
    const raw = await repo.rawObject(hash);
    return [raw.type, ...raw.bytes];
  }, result.blob);
  assert.deepEqual(persisted, ["blob", 0, 1, 255]);

  const delta = await page.evaluate(async () => {
    const { openOpfsRepository } = await import("./opfs.js");
    const root = await navigator.storage.getDirectory();
    const repo = await openOpfsRepository(await root.getDirectoryHandle("repo-7"));
    const { commit, hash } = await repo.head();
    const parent = await repo.object(commit.parents[0]);
    const tree = await repo.object(parent.commit.tree);
    const object = await repo.rawObject(tree.entries[0].hash);
    return [hash, tree.entries[0].hash, object.type, object.bytes.length];
  });
  assert.deepEqual(delta, [
    "13190c049f424b850ef398faa4048671c4bb464d",
    "db8b4b08da60fba8e2b5edab88f9cbaa01972293",
    "blob",
    78000,
  ]);

  const index = await page.evaluate(async () => {
    const { openOpfsRepository } = await import("./opfs.js");
    const root = await navigator.storage.getDirectory();
    const dir = await root.getDirectoryHandle("stage", { create: true });
    const git = await dir.getDirectoryHandle(".git", { create: true });
    await git.getDirectoryHandle("objects", { create: true });
    const repo = await openOpfsRepository(dir);
    await repo.stageFile(Uint8Array.of(100), Uint8Array.of(0));
    await repo.stageFile(Uint8Array.of(100, 47, 255), Uint8Array.of(0, 1, 255), 0o100755);
    const file = await (await git.getFileHandle("index")).getFile();
    return [...new Uint8Array(await file.arrayBuffer())];
  });
  const temp = mkdtempSync(join(tmpdir(), "tinygit-stage-"));
  const indexPath = join(temp, "index");
  writeFileSync(indexPath, Buffer.from(index));
  try {
    const staged = execFileSync("git", ["ls-files", "--stage", "-z"], {
      cwd: fileURLToPath(new URL("..", import.meta.url)),
      env: { ...process.env, GIT_INDEX_FILE: indexPath },
    });
    assert.deepEqual(staged, Buffer.concat([
      Buffer.from("100755 494b1410a95b9ef0a980c33411fbf7d564472741 0\td/"),
      Buffer.of(255, 0),
    ]));
  } finally {
    unlinkSync(indexPath);
    rmdirSync(temp);
  }

  const committed = await page.evaluate(async () => {
    const { openOpfsRepository } = await import("./opfs.js");
    const root = await navigator.storage.getDirectory();
    const dir = await root.getDirectoryHandle("stage");
    const git = await dir.getDirectoryHandle(".git");
    const head = await git.getFileHandle("HEAD", { create: true });
    const writer = await head.createWritable();
    await writer.write("ref: refs/heads/main\n");
    await writer.close();
    const repo = await openOpfsRepository(dir);

    const author = "Alex <alex@example.com> 1000000000 +0000";
    const first = await repo.commit("message", { author, expectedHead: null });
    let stale;
    try {
      await repo.commit("stale", { author, expectedHead: null });
    } catch (error) {
      stale = error.message;
    }

    const prototype = FileSystemFileHandle.prototype;
    const move = prototype.move;
    let failed;
    try {
      prototype.move = function (name) {
        if (name === "main") throw new Error("ref write failed");
        return move.call(this, name);
      };
      await repo.commit("failed", { author, expectedHead: first });
    } catch (error) {
      failed = error.message;
    } finally {
      prototype.move = move;
    }
    const afterFailure = await repo.head();
    const second = await repo.commit("second", { author, expectedHead: first });
    const afterSecond = await repo.head();
    return {
      first, stale, failed, tree: afterFailure.commit.tree, afterFailure: afterFailure.hash,
      second, afterSecond: afterSecond.hash, parents: afterSecond.commit.parents,
      head: await (await head.getFile()).text(),
    };
  });
  assert.equal(committed.first, "3ad1ae335f4d17140c95a419b3e2a3b1868a0d61");
  assert.equal(committed.tree, "37fd555d7b33709f9ee553d25bd22403a183087e");
  assert.equal(committed.stale, "HEAD changed");
  assert.equal(committed.failed, "ref write failed");
  assert.equal(committed.afterFailure, committed.first);
  assert.equal(committed.afterSecond, committed.second);
  assert.deepEqual(committed.parents, [committed.first]);
  assert.equal(committed.head, "ref: refs/heads/main\n");

  const existing = await page.evaluate(async () => {
    const { openOpfsRepository } = await import("./opfs.js");
    const root = await navigator.storage.getDirectory();
    const repo = await openOpfsRepository(await root.getDirectoryHandle("repo-5"));
    const { hash } = await repo.head();
    await repo.stageFile(new TextEncoder().encode("wasm.txt"), Uint8Array.of(0, 1, 255));
    await repo.commit("OPFS", {
      author: "Alex <alex@example.com> 1000000000 +0000",
      expectedHead: hash,
    });
    const { commit } = await repo.head();
    const tree = await repo.object(commit.tree);
    return { parents: commit.parents, files: tree.entries.map(entry => new TextDecoder().decode(entry.name)) };
  });
  assert.deepEqual(existing.parents, ["424c4cc289103566a3286af3d01b30a755f1eeef"]);
  assert.ok(existing.files.includes("wasm.txt"));
} finally {
  await browser.close();
}
