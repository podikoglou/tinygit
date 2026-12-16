import init, { decodeLooseObject, decodeRef, lookupPackedRef, prepareBlob } from "./pkg/tinygit_wasm.js";

const encoder = new TextEncoder();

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

function notFound(code, name) {
  return Object.assign(new Error(`${code}: ${name}`), { code });
}

export async function openOpfsRepository(directory) {
  await init();
  const git = await directory.getDirectoryHandle(".git");
  await git.getDirectoryHandle("objects");

  async function load(hash) {
    const path = objectPath(hash);
    const bytes = await readFile(git, path);
    if (!bytes) throw notFound("ObjectNotFound", hash);
    try {
      return decodeLooseObject(bytes, hash);
    } catch (cause) {
      throw new Error(`${path}: ${cause.message}`, { cause });
    }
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
        await navigator.locks.request("tinygit:opfs", async () => {
          const path = objectPath(hash);
          if (await fileHandle(git, path)) {
            (await load(hash)).free();
            return;
          }
          const file = await fileHandle(git, path, true);
          const writer = await file.createWritable();
          try {
            await writer.write(blob.compressed);
            await writer.close();
          } catch (error) {
            await writer.abort().catch(() => {});
            throw error;
          }
        });
        return hash;
      } finally {
        blob.free();
      }
    },
  };
}
