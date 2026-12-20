// Node 22+ after installing the frontend workspace, or with graphql in NODE_PATH.
import assert from "node:assert/strict"
import { readFileSync, readdirSync } from "node:fs"
import { createRequire } from "node:module"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const tests = dirname(fileURLToPath(import.meta.url))
const packages = resolve(tests, "../../..")
const require = createRequire(join(packages, "hoppscotch-common/package.json"))
const {
  assertValidSchema, buildClientSchema, buildSchema, getIntrospectionQuery,
  lexicographicSortSchema, parse, print, printSchema, validate, visit,
} = require("graphql")

const reference = buildSchema(readFileSync(join(tests, "../schema.gql"), "utf8"))
assertValidSchema(reference)

// Keep defaults, deprecations, list nullability, field signatures and enum
// values. Description text and declaration order are not part of this check.
function signature(schema) {
  const sorted = parse(printSchema(lexicographicSortSchema(schema)))
  return print(visit(sorted, {
    enter(node) {
      if (node.description) return { ...node, description: undefined }
    },
  }))
}

async function introspect(endpoint) {
  const response = await fetch(endpoint, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ query: getIntrospectionQuery({ descriptions: false }) }),
    signal: AbortSignal.timeout(15000),
  })
  assert.ok(response.ok, `Introspection failed with HTTP ${response.status}`)
  const result = await response.json()
  assert.ok(!result.errors?.length, JSON.stringify(result.errors))
  const live = buildClientSchema(result.data)
  assertValidSchema(live)
  assert.equal(signature(live), signature(reference))
  console.log("Live GraphQL signatures match the exported schema")
  return live
}

const schema = process.argv[2] ? await introspect(process.argv[2]) : reference
let count = 0
for (const pkg of ["hoppscotch-common", "hoppscotch-selfhost-web", "hoppscotch-sh-admin"]) {
  const src = join(packages, pkg, "src")
  const docs = readdirSync(src, { recursive: true }).filter(file => file.endsWith(".graphql"))
  assert.ok(docs.length, `No GraphQL documents found in ${src}`)
  for (const file of docs.sort()) {
    const doc = parse(readFileSync(join(src, file), "utf8"))
    const errors = validate(schema, doc)
    assert.ok(!errors.length, `${pkg}/${file}\n${errors.join("\n")}`)
  }
  console.log(`${pkg}: ${docs.length} documents`)
  count += docs.length
}
console.log(`Validated ${count} frontend documents`)
