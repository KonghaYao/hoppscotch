// Frontend codegen also runs on machines without a Rust toolchain or database.
import { copyFile, mkdir } from "node:fs/promises"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const base = dirname(fileURLToPath(import.meta.url))
const output = process.env.GQL_SCHEMA_EMIT_LOCATION
  ? resolve(base, "dist/src", process.env.GQL_SCHEMA_EMIT_LOCATION)
  : resolve(base, "../../gql-gen/backend-schema.gql")
await mkdir(dirname(output), { recursive: true })
await copyFile(resolve(base, "rust/schema.gql"), output)
