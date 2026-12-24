// The rules of the BrowserPool CRD, asked of the API server itself. Nothing is created.
import assert from "node:assert/strict";
import { test } from "node:test";
import { kubectl, noKube } from "./kube.mjs";

const apply = (toleration) =>
  kubectl(["apply", "--dry-run=server", "-f", "-"], {
    input: JSON.stringify({
      apiVersion: "hearth.testzeus.com/v1alpha1",
      kind: "BrowserPool",
      metadata: { name: "e2e-tolerations" },
      spec: { engine: "chromium", playwrightVersion: "1.65", tolerations: [toleration] },
    }),
  });

test("a pool takes the tolerations a pod may have", { skip: noKube }, () => {
  for (const good of [
    { operator: "Exists" },
    { key: "example.com/browsers", operator: "Exists", effect: "NoSchedule" },
    { key: "spot", value: "yes", effect: "NoExecute", tolerationSeconds: 30 },
    { key: "spot", operator: "Equal", value: "" },
    { key: "a".repeat(63), value: "b".repeat(63) },
    { key: `${"a".repeat(253)}/x`, operator: "Exists" },
  ]) {
    apply(good);
  }
});

test("a pool refuses the tolerations a pod may not have", { skip: noKube }, () => {
  for (const [bad, why] of [
    [{ key: "spot", operator: "Exists", value: "yes" }, /Exists takes no value/],
    [{ value: "yes" }, /without a key needs operator Exists/],
    [{ key: "spot", operator: "Exists", tolerationSeconds: 5 }, /needs effect NoExecute/],
    [{ key: "spot", operator: "exists" }, /Unsupported value/],
    [{ key: "spot", operator: "Exists", effect: "Never" }, /Unsupported value/],
    [{ key: "not a valid key!", operator: "Exists" }, /should match/],
    [{ key: "a/b/c", operator: "Exists" }, /should match/],
    [{ key: "a".repeat(64), operator: "Exists" }, /should match/],
    [{ key: `${"a".repeat(254)}/x`, operator: "Exists" }, /before the slash/],
    [{ key: "spot", value: "b".repeat(64) }, /may not be more than 63|Too long/],
    [{ key: "spot", value: "no spaces" }, /should match/],
  ]) {
    assert.throws(
      () => apply(bad),
      (e) => why.test(e.stderr) || assert.fail(`${JSON.stringify(bad)}: ${e.stderr}`),
      `accepted ${JSON.stringify(bad)}`,
    );
  }
});
