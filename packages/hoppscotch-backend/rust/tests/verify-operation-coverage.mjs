// Match the submitted operation roots to the service definition. Never log variables.
import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { createRequire } from "node:module"

const require = createRequire(new URL("../../../hoppscotch-common/package.json", import.meta.url))
const { buildSchema, parse } = require("graphql")
const schema = buildSchema(readFileSync(new URL("../schema.gql", import.meta.url), "utf8"))
const observed = new Set()
const lines = readFileSync(process.env.OPERATION_LOG, "utf8").trim().split("\n")
for (const text of new Set(lines)) {
  const doc = parse(JSON.parse(text))
  for (const op of doc.definitions) {
    if (op.kind !== "OperationDefinition") continue
    for (const entry of op.selectionSet.selections) {
      if (entry.kind === "Field") observed.add(op.operation + "." + entry.name.value)
    }
  }
}
for (const name of ["Query", "Mutation", "Subscription"]) {
  const fields = Object.keys(schema.getType(name).getFields())
  const missing = fields.filter(f => !observed.has(name.toLowerCase() + "." + f))
  assert.deepEqual(missing, [], "Missing " + name + " operations: " + missing.join(", "))
  console.log(name + " roots submitted: " + fields.length + "/" + fields.length)
}
