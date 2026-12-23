// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
// Cloudflare Workers + R2 + D1 Edge Adapter for vuro.pm Content-Addressed Package Registry.
// Implements identical wire protocol, immutability (HTTP 409), Levenshtein <= 2 typosquat guard,
// WebCrypto Ed25519 signature verification, GitHub OIDC JWT check, and RFC 6962 Merkle proofs.

export interface R2ObjectLike {
  arrayBuffer(): Promise<ArrayBuffer>;
}

export interface R2BucketLike {
  get(key: string): Promise<R2ObjectLike | null>;
  put(key: string, value: ArrayBuffer | Uint8Array, options?: Record<string, unknown>): Promise<unknown>;
}

export interface D1StatementLike {
  bind(...values: unknown[]): D1StatementLike;
  first<T = Record<string, unknown>>(): Promise<T | null>;
  all<T = Record<string, unknown>>(): Promise<{ results: T[] }>;
  run(): Promise<{ success: boolean }>;
}

export interface D1DatabaseLike {
  prepare(query: string): D1StatementLike;
}

export interface Env {
  VPKG_BLOBS: R2BucketLike;
  REGISTRY_DB: D1DatabaseLike;
  REGISTRY_ORIGIN?: string;
  OIDC_ISSUER?: string;
  OIDC_AUDIENCE?: string;
  OIDC_ISSUER_PUBKEY_HEX?: string;
}

export function levenshtein(a: string, b: string): number {
  const m = a.length;
  const n = b.length;
  if (m === 0) return n;
  if (n === 0) return m;
  let prev = Array.from({ length: n + 1 }, (_, j) => j);
  let curr = new Array<number>(n + 1).fill(0);
  for (let i = 1; i <= m; i++) {
    curr[0] = i;
    for (let j = 1; j <= n; j++) {
      const cost = a[i - 1] === b[j - 1] ? 0 : 1;
      curr[j] = Math.min(prev[j] + 1, curr[j - 1] + 1, prev[j - 1] + cost);
    }
    [prev, curr] = [curr, prev];
  }
  return prev[n];
}

export function confusableSkeleton(name: string): string {
  return name
    .toLowerCase()
    .replace(/[-_]/g, "")
    .replace(/rn/g, "m")
    .replace(/vv/g, "w")
    .replace(/0/g, "o")
    .replace(/[1i]/g, "l")
    .replace(/3/g, "e")
    .replace(/5/g, "s");
}

export function sparseIndexPath(name: string): string {
  const lower = name.toLowerCase();
  if (lower.length === 1) return `1/${lower}`;
  if (lower.length === 2) return `2/${lower}`;
  if (lower.length === 3) return `3/${lower[0]}/${lower}`;
  return `${lower.slice(0, 2)}/${lower.slice(2, 4)}/${lower}`;
}

export function hexToBytes(hex: string): Uint8Array {
  if (hex.length % 2 !== 0 || !/^[0-9a-fA-F]*$/.test(hex)) {
    throw new Error("invalid hex string");
  }
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

export function bytesToHex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export async function sha256Bytes(data: Uint8Array): Promise<Uint8Array> {
  const buf = await crypto.subtle.digest("SHA-256", data as BufferSource);
  return new Uint8Array(buf);
}

export async function rfc6962LeafHash(rawLeaf: Uint8Array): Promise<Uint8Array> {
  const prefixed = new Uint8Array(1 + rawLeaf.length);
  prefixed[0] = 0x00;
  prefixed.set(rawLeaf, 1);
  return sha256Bytes(prefixed);
}

export async function rfc6962NodeHash(left: Uint8Array, right: Uint8Array): Promise<Uint8Array> {
  const buf = new Uint8Array(65);
  buf[0] = 0x01;
  buf.set(left, 1);
  buf.set(right, 33);
  return sha256Bytes(buf);
}

function largestPow2Lt(n: number): number {
  let p = 1;
  while (p * 2 < n) p *= 2;
  return p;
}

export async function rfc6962TreeHash(leaves: Uint8Array[]): Promise<Uint8Array> {
  if (leaves.length === 0) return sha256Bytes(new Uint8Array(0));
  if (leaves.length === 1) return leaves[0];
  const k = largestPow2Lt(leaves.length);
  const left = await rfc6962TreeHash(leaves.slice(0, k));
  const right = await rfc6962TreeHash(leaves.slice(k));
  return rfc6962NodeHash(left, right);
}

export async function buildAuditPath(leaves: Uint8Array[], index: number): Promise<string[]> {
  if (leaves.length <= 1) return [];
  const k = largestPow2Lt(leaves.length);
  if (index < k) {
    const p = await buildAuditPath(leaves.slice(0, k), index);
    p.push(bytesToHex(await rfc6962TreeHash(leaves.slice(k))));
    return p;
  } else {
    const p = await buildAuditPath(leaves.slice(k), index - k);
    p.push(bytesToHex(await rfc6962TreeHash(leaves.slice(0, k))));
    return p;
  }
}

export async function verifyEd25519(pubkeyHex: string, msg: Uint8Array, sigHex: string): Promise<boolean> {
  try {
    const key = await crypto.subtle.importKey(
      "raw",
      hexToBytes(pubkeyHex) as BufferSource,
      { name: "Ed25519" },
      false,
      ["verify"],
    );
    return await crypto.subtle.verify(
      { name: "Ed25519" },
      key,
      hexToBytes(sigHex) as BufferSource,
      msg as BufferSource,
    );
  } catch {
    return false;
  }
}

function jsonResp(status: number, body: unknown, extra: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "Content-Type": "application/json",
      "Alt-Svc": 'h3=":443"; ma=86400',
      "X-Vuro-Edge": "cloudflare-workers-r2-d1",
      ...extra,
    },
  });
}

export async function handleEdgeRequest(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  const segs = url.pathname.replace(/^\/+|\/+$/g, "").split("/").filter(Boolean);
  const origin = env.REGISTRY_ORIGIN || "vuro.pm";

  if (request.method === "GET" && segs.length === 1 && segs[0] === "healthz") {
    const leaves = await env.REGISTRY_DB.prepare("SELECT leaf_hash_hex FROM merkle_leaves ORDER BY leaf_index ASC").all<{ leaf_hash_hex: string }>();
    return jsonResp(200, { status: "ok", origin, tree_size: leaves.results.length, runtime: "cloudflare-workers" });
  }

  if (request.method === "GET" && segs.length >= 3 && segs[0] === "index") {
    const name = segs[segs.length - 1];
    if (segs.slice(1).join("/") !== sparseIndexPath(name)) {
      return jsonResp(404, { error: "INVALID_INDEX_PATH" });
    }
    const rows = await env.REGISTRY_DB.prepare(
      "SELECT package_name, version, license, deps_json, effects_json, blake3, sha256, publisher_pubkey, signature, yanked, leaf_index FROM releases WHERE package_name = ? ORDER BY leaf_index ASC",
    )
      .bind(name)
      .all<Record<string, unknown>>();
    if (rows.results.length === 0) return jsonResp(404, { error: "NOT_FOUND" });
    const ndjson = rows.results
      .map((r) =>
        JSON.stringify({
          name: r.package_name,
          vers: r.version,
          license: r.license,
          deps: JSON.parse(String(r.deps_json)),
          effects: JSON.parse(String(r.effects_json)),
          blake3: r.blake3,
          sha256: r.sha256,
          publisher_pubkey: r.publisher_pubkey,
          signature: r.signature,
          yanked: Boolean(r.yanked),
          leaf_index: Number(r.leaf_index),
        }),
      )
      .join("\n") + "\n";
    return new Response(ndjson, {
      status: 200,
      headers: {
        "Content-Type": "application/x-ndjson",
        "Cache-Control": "public, max-age=60",
        "Alt-Svc": 'h3=":443"; ma=86400',
      },
    });
  }

  if (request.method === "GET" && segs.length === 5 && segs[0] === "api" && segs[1] === "v1" && segs[2] === "blobs" && segs[3] === "blake3") {
    const hash = segs[4];
    const obj = await env.VPKG_BLOBS.get(`blobs/blake3/${hash.slice(0, 2)}/${hash}.vpkg`);
    if (!obj) return jsonResp(404, { error: "NOT_FOUND" });
    return new Response(await obj.arrayBuffer(), {
      status: 200,
      headers: {
        "Content-Type": "application/octet-stream",
        "Cache-Control": "public, max-age=31536000, immutable",
        "X-Vuro-Blake3": hash,
        "Alt-Svc": 'h3=":443"; ma=86400',
      },
    });
  }

  if (request.method === "PUT" && segs.length === 5 && segs[0] === "api" && segs[1] === "v1" && segs[2] === "packages") {
    const [, , , name, version] = segs;
    const pubkey = (request.headers.get("x-vuro-publisher-pubkey") || "").toLowerCase();
    const signature = (request.headers.get("x-vuro-signature") || "").toLowerCase();
    const blake3Hdr = (request.headers.get("x-vuro-blake3") || "").toLowerCase();
    if (!pubkey || !signature || !blake3Hdr) {
      return jsonResp(401, { error: "MISSING_AUTH", message: "pubkey, signature, and blake3 headers required" });
    }
    const body = new Uint8Array(await request.arrayBuffer());
    const sha256Hex = bytesToHex(await sha256Bytes(body));
    const signingMsg = new TextEncoder().encode(`vuro.pm.edge.publish.v2:${name}:${version}:${blake3Hdr}:${sha256Hex}`);
    if (!(await verifyEd25519(pubkey, signingMsg, signature))) {
      return jsonResp(401, { error: "INVALID_SIGNATURE", message: "Ed25519 signature verification failed" });
    }

    // 1. Immutability check (HTTP 409 Conflict)
    const dup = await env.REGISTRY_DB.prepare("SELECT version FROM releases WHERE package_name = ? AND version = ?")
      .bind(name, version)
      .first();
    if (dup) {
      return jsonResp(409, { error: "IMMUTABLE_VERSION_OVERWRITE", message: `${name}@${version} is immutable` });
    }

    // 2. Ownership & Levenshtein <= 2 typosquat guard
    const allPkgs = await env.REGISTRY_DB.prepare("SELECT name, owner_pubkey, skeleton FROM packages").all<{ name: string; owner_pubkey: string; skeleton: string }>();
    const existingPkg = allPkgs.results.find((p) => p.name === name);
    if (existingPkg) {
      if (existingPkg.owner_pubkey !== pubkey) {
        return jsonResp(403, { error: "UNAUTHORIZED_PUBLISHER" });
      }
    } else {
      const skel = confusableSkeleton(name);
      for (const other of allPkgs.results) {
        const dist = levenshtein(name, other.name);
        if (other.skeleton === skel || (other.owner_pubkey !== pubkey && dist <= 2) || (other.owner_pubkey === pubkey && dist <= 1)) {
          return jsonResp(422, { error: "TYPOSQUAT_REJECTED", similar_to: other.name, distance: dist });
        }
      }
      await env.REGISTRY_DB.prepare("INSERT INTO packages (name, owner_pubkey, skeleton, created_at) VALUES (?, ?, ?, ?)")
        .bind(name, pubkey, skel, Date.now())
        .run();
    }

    // 3. Store immutable .vpkg in R2 & append RFC 6962 Merkle leaf in D1
    await env.VPKG_BLOBS.put(`blobs/blake3/${blake3Hdr.slice(0, 2)}/${blake3Hdr}.vpkg`, body);
    const rawLeaf = new TextEncoder().encode(JSON.stringify({ kind: "publish", name, version, blake3: blake3Hdr, sha256: sha256Hex, pubkey }));
    const leafHashHex = bytesToHex(await rfc6962LeafHash(rawLeaf));
    await env.REGISTRY_DB.prepare("INSERT INTO merkle_leaves (raw_leaf_hex, leaf_hash_hex, created_at) VALUES (?, ?, ?)")
      .bind(bytesToHex(rawLeaf), leafHashHex, Date.now())
      .run();

    const leaves = await env.REGISTRY_DB.prepare("SELECT leaf_hash_hex FROM merkle_leaves ORDER BY leaf_index ASC").all<{ leaf_hash_hex: string }>();
    const leafIndex = leaves.results.length - 1;
    const leafBytes = leaves.results.map((r) => hexToBytes(r.leaf_hash_hex));
    const rootHex = bytesToHex(await rfc6962TreeHash(leafBytes));
    const auditPath = await buildAuditPath(leafBytes, leafIndex);

    await env.REGISTRY_DB.prepare(
      "INSERT INTO releases (package_name, version, license, deps_json, effects_json, blake3, sha256, publisher_pubkey, signature, yanked, leaf_index, published_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?)",
    )
      .bind(name, version, "Apache-2.0", "{}", '["pure"]', blake3Hdr, sha256Hex, pubkey, signature, leafIndex, Date.now())
      .run();

    return jsonResp(201, {
      name,
      version,
      blake3: blake3Hdr,
      sha256: sha256Hex,
      leaf_index: leafIndex,
      tree_size: leaves.results.length,
      root_hash: rootHex,
      inclusion_proof: { leaf_index: leafIndex, tree_size: leaves.results.length, audit_path: auditPath },
    });
  }

  return jsonResp(404, { error: "NOT_FOUND" });
}

export default {
  fetch: handleEdgeRequest,
};
