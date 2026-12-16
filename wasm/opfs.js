import init, {
  decodeLooseObject, decodeRef, IndexedPack, lookupPackedRef, PackData, prepareBlob, prepareCommit, stageFile,
} from "./pkg/tinygit_wasm.js";

const encoder = new TextEncoder();
const packLimit = 64 * 1024 * 1024;

function objectPath(hash) {
  if (typeof hash !== "string" || !/^[0-9a-f]{40}$/.test(hash)) {
    throw new TypeError("expected a SHA-1 object ID");
  }
  return `objects/${hash.slice(0, 2)}/${hash.slice(2)}`;
}

async function fileHandle(root, path, create = false) {
  const parts = path.split("/");
  const name = parts.pop();
  try {
    for (const part of parts) root = await root.getDirectoryHandle(part, { create });
    return await root.getFileHandle(name, { create });
  } catch (error) {
    if (!create && error.name === "NotFoundError") return null;
    throw error;
  }
}

async function readFile(root, path) {
  const handle = await fileHandle(root, path);
  if (!handle) return null;
  return new Uint8Array(await (await handle.getFile()).arrayBuffer());
}

async function writeFile(root, path, bytes) {
  const parts = path.split("/");
  const name = parts.pop();
  for (const part of parts) root = await root.getDirectoryHandle(part, { create: true });
  const temporary = `tinygit-${crypto.randomUUID()}.tmp`;
  const file = await root.getFileHandle(temporary, { create: true });
  let writer;
  try {
    writer = await file.createWritable();
    await writer.write(bytes);
    await writer.close();
    await file.move(name);
  } catch (error) {
    await writer?.abort().catch(() => {});
    await root.removeEntry(temporary).catch(() => {});
    throw error;
  }
}

function notFound(code, name) {
  return Object.assign(new Error(`${code}: ${name}`), { code });
}

async function packIndexes(objects) {
  let directory;
  try {
    directory = await objects.getDirectoryHandle("pack");
  } catch (error) {
    if (error.name === "NotFoundError") return [];
    throw error;
  }
  const indexes = [];
  for await (const [name, handle] of directory.entries()) {
    if (handle.kind !== "file" || !/^pack-[0-9a-f]{40}\.idx$/.test(name)) continue;
    const packName = `${name.slice(0, -4)}.pack`;
    const pack = await fileHandle(directory, packName);
    if (!pack) continue;
    const file = await handle.getFile();
    if (file.size > packLimit) throw new Error(`${name}: index exceeds ${packLimit} bytes`);
    const index = new IndexedPack(name, new Uint8Array(await file.arrayBuffer()));
    indexes.push({ pack, index });
  }
  return indexes;
}

export async function openOpfsRepository(directory) {
  await init();
  const git = await directory.getDirectoryHandle(".git");
  const objects = await git.getDirectoryHandle("objects");
  let indexes;
  let cachedPack;

  async function loadLoose(hash) {
    const path = objectPath(hash);
    const bytes = await readFile(git, path);
    if (!bytes) throw notFound("ObjectNotFound", hash);
    try {
      return decodeLooseObject(bytes, hash);
    } catch (cause) {
      throw new Error(`${path}: ${cause.message}`, { cause });
    }
  }

  async function load(hash) {
    objectPath(hash);
    for (const { pack, index } of await (indexes ??= packIndexes(objects))) {
      if (!index.contains(hash)) continue;
      if (cachedPack?.file !== pack) {
        const file = await pack.getFile();
        if (file.size > packLimit) throw new Error(`${file.name}: pack exceeds ${packLimit} bytes`);
        const data = new PackData(new Uint8Array(await file.arrayBuffer()));
        cachedPack?.data.free();
        cachedPack = { file: pack, data };
      }
      return index.read(cachedPack.data, hash);
    }
    return loadLoose(hash);
  }

  async function reference(name) {
    if (name !== "HEAD" && (!name.startsWith("refs/") ||
      name.split("/").some(part => !part || part.startsWith(".") || part.includes("\\") ||
        part.includes("\0")))) {
      throw new Error(`invalid reference: ${name}`);
    }
    const loose = await readFile(git, name);
    if (loose) return decodeRef(loose);
    const packed = await readFile(git, "packed-refs");
    return packed ? lookupPackedRef(packed, name) : undefined;
  }

  async function resolveHead() {
    const seen = new Set();
    let name = "HEAD";
    while (!seen.has(name)) {
      seen.add(name);
      const pointer = await reference(name);
      if (!pointer) return { name };
      try {
        const hash = pointer.hash;
        if (hash) return { name, hash };
        name = pointer.target;
      } finally {
        pointer.free();
      }
    }
    throw new Error(`symbolic reference cycle: ${name}`);
  }

  async function object(hash) {
    const raw = await load(hash);
    try {
      return raw.parse();
    } finally {
      raw.free();
    }
  }

  async function storeObject(hash, compressed) {
    const path = objectPath(hash);
    if (await fileHandle(git, path)) {
      (await loadLoose(hash)).free();
      return;
    }
    await writeFile(git, path, compressed);
  }

  return {
    object,

    async head() {
      const { name, hash } = await resolveHead();
      if (!hash) throw notFound("RefNotFound", name);
      const parsed = await object(hash);
      if (parsed.type !== "commit") throw new Error("HEAD does not point to a commit");
      return { commit: parsed.commit, hash };
    },

    async rawObject(hash) {
      const object = await load(hash);
      try {
        return { type: object.type, bytes: object.bytes };
      } finally {
        object.free();
      }
    },

    async readObject(hash) {
      const object = await load(hash);
      try {
        return { type: object.type, size: object.size, hash };
      } finally {
        object.free();
      }
    },

    async writeBlob(data) {
      const blob = prepareBlob(typeof data === "string" ? encoder.encode(data) : data);
      try {
        const hash = blob.hash;
        await navigator.locks.request("tinygit:opfs", () => storeObject(hash, blob.compressed));
        return hash;
      } finally {
        blob.free();
      }
    },

    async stageFile(path, data, mode = 0o100644) {
      if (!(path instanceof Uint8Array) || !(data instanceof Uint8Array)) {
        throw new TypeError("expected path and file bytes");
      }
      if (mode !== 0o100644 && mode !== 0o100755) throw new TypeError("invalid file mode");
      return navigator.locks.request("tinygit:opfs", async () => {
        const blob = prepareBlob(data);
        try {
          const index = await readFile(git, "index");
          const hash = blob.hash;
          const staged = stageFile(index ?? undefined, path, hash, data.length, mode);
          await storeObject(hash, blob.compressed);
          await writeFile(git, "index", staged);
          return hash;
        } finally {
          blob.free();
        }
      });
    },

    async commit(message, { author, committer = author, expectedHead }) {
      if (expectedHead !== null) objectPath(expectedHead);
      if (typeof author !== "string" || typeof committer !== "string") {
        throw new TypeError("expected Git author and committer lines");
      }
      const description = typeof message === "string" ? encoder.encode(message) : message;
      if (!(description instanceof Uint8Array)) throw new TypeError("expected a commit message");
      return navigator.locks.request("tinygit:opfs", async () => {
        const { name, hash } = await resolveHead();
        if (name === "HEAD" && !hash) throw notFound("RefNotFound", name);
        if ((hash ?? null) !== expectedHead) throw new Error("HEAD changed");

        const index = await readFile(git, "index");
        const parent = hash ? await load(hash) : undefined;
        const commit = prepareCommit(index ?? undefined, description, author, committer, parent);
        try {
          for (let object = commit.next(); object; object = commit.next()) {
            try {
              await storeObject(object.hash, object.compressed);
            } finally {
              object.free();
            }
          }

          const current = await resolveHead();
          if (current.name !== name || current.hash !== hash) throw new Error("HEAD changed");
          const id = commit.hash;
          await writeFile(git, name, encoder.encode(`${id}\n`));
          return id;
        } finally {
          commit.free();
        }
      });
    },
  };
}
