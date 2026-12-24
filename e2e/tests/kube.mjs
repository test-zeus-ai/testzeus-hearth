// kubectl for the tests that need the cluster itself, not only the farm's URL.
import { execFileSync } from "node:child_process";

export const ns = process.env.HEARTH_NAMESPACE ?? "hearth";

/** Runs kubectl in the farm's namespace and returns what it prints. Throws with stderr if it fails. */
export const kubectl = (args, { input, namespace = ns } = {}) =>
  execFileSync("kubectl", ["-n", namespace, ...args], { encoding: "utf8", input, stdio: ["pipe", "pipe", "pipe"] });

let canKube = false;
try {
  kubectl(["get", "pods"]);
  canKube = true;
} catch {}

/** For `test(name, { skip: noKube }, ...)`. */
export const noKube = !canKube && "needs kubectl access";
