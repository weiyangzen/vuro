-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
-- Cloudflare D1 Schema for vuro.pm Sovereign Content-Addressed Package Registry

CREATE TABLE IF NOT EXISTS packages (
    name TEXT PRIMARY KEY,
    owner_pubkey TEXT NOT NULL,
    skeleton TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS releases (
    package_name TEXT NOT NULL,
    version TEXT NOT NULL,
    license TEXT NOT NULL,
    deps_json TEXT NOT NULL,
    effects_json TEXT NOT NULL,
    blake3 TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    publisher_pubkey TEXT NOT NULL,
    signature TEXT NOT NULL,
    yanked INTEGER NOT NULL DEFAULT 0,
    yank_reason TEXT,
    leaf_index INTEGER NOT NULL,
    oidc_repository TEXT,
    published_at INTEGER NOT NULL,
    PRIMARY KEY (package_name, version),
    FOREIGN KEY (package_name) REFERENCES packages(name)
);

CREATE INDEX IF NOT EXISTS idx_releases_blake3 ON releases(blake3);

CREATE TABLE IF NOT EXISTS merkle_leaves (
    leaf_index INTEGER PRIMARY KEY AUTOINCREMENT,
    raw_leaf_hex TEXT NOT NULL,
    leaf_hash_hex TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS oidc_trust_policies (
    package_name TEXT PRIMARY KEY,
    github_repository TEXT NOT NULL,
    workflow_ref TEXT NOT NULL
);
