// What `browser.networkPolicy.allowPublic: false` leaves open, tried on the cluster: the chart's
// policy in a namespace of its own, with small pods in place of a browser, a gateway and a stranger.
// Needs helm, kubectl and a network plugin that enforces NetworkPolicy (kind's does).
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { eventually } from "./farm.mjs";
import { kubectl, noKube } from "./kube.mjs";

const chart = fileURLToPath(new URL("../../charts/hearth", import.meta.url));
let helm = true;
try {
  execFileSync("helm", ["version"], { stdio: "ignore" });
} catch {
  helm = false;
}
const skip = noKube || (!helm && "needs helm");

const namespace = `hearth-e2e-net-${process.pid}`;
/** The farm's own browser image: it is on the node already, and has node. */
function browserImage() {
  const images = kubectl(["get", "pods", "-o", "jsonpath={.items[*].spec.containers[*].image}"]).split(/\s+/);
  const image = images.find((i) => /(^|\/)hearth-browser[:@]/.test(i));
  assert.ok(image, `no Playwright browser pod in the farm to take the image from: ${images.join(", ")}`);
  return image;
}
const k = (args, input) => kubectl(args, { namespace, input });
const labels = (component) => ({ "app.kubernetes.io/instance": "t", "app.kubernetes.io/component": component });

const pod = (name, image, podLabels) => ({
  apiVersion: "v1",
  kind: "Pod",
  metadata: { name, labels: podLabels },
  spec: {
    terminationGracePeriodSeconds: 0,
    containers: [
      {
        name: "main",
        image,
        imagePullPolicy: "IfNotPresent",
        command: ["node", "-e", 'require("net").createServer((s) => s.end()).listen(8080)'],
      },
    ],
  },
});

/** Whether `from` can open a connection to `host:port`. */
function reaches(from, host, port) {
  const js = `const s = require("net").connect({ host: ${JSON.stringify(host)}, port: ${port}, timeout: 3000 });
    s.on("connect", () => { console.log("open"); process.exit(); });
    for (const e of ["error", "timeout"]) s.on(e, () => { console.log("closed"); process.exit(); });`;
  return k(["exec", from, "--", "node", "-e", js]).trim() === "open";
}

after(() => {
  if (!skip) kubectl(["delete", "namespace", namespace, "--wait=false", "--ignore-not-found"]);
});

test("allowPublic: false leaves a browser pod the gateway and DNS only", { skip }, async (t) => {
  const image = browserImage();
  kubectl(["create", "namespace", namespace]);
  const items = [
    pod("browser", image, labels("browser")),
    pod("gateway", image, labels("gateway")),
    pod("stranger", image, {}),
  ];
  k(["apply", "-f", "-"], JSON.stringify({ apiVersion: "v1", kind: "List", items }));
  k(["wait", "--for=condition=Ready", "pod", "--all", "--timeout=120s"]);
  const ip = (name) => k(["get", "pod", name, "-o", "jsonpath={.status.podIP}"]);
  const [gateway, stranger, browser] = [ip("gateway"), ip("stranger"), ip("browser")];
  const outside = process.env.HEARTH_E2E_PUBLIC ?? "1.1.1.1";
  // Before the policy everything is open, so a closed door below is the policy's work.
  assert.ok(reaches("browser", stranger, 8080));
  const online = reaches("browser", outside, 443);
  if (!online) t.diagnostic(`${outside}:443 cannot be reached from this cluster at all; not tried`);

  const policy = execFileSync(
    "helm",
    ["template", "t", chart, "-n", namespace, "-s", "templates/networkpolicy.yaml", "--set", "browser.networkPolicy.allowPublic=false"],
    { encoding: "utf8" },
  );
  k(["apply", "-f", "-"], policy);
  await eventually(() => !reaches("browser", stranger, 8080), {
    timeout: 60_000,
    what: "the policy to be enforced (does this cluster's network plugin enforce NetworkPolicy?)",
  });
  assert.ok(reaches("browser", gateway, 8080), "a browser cannot reach the gateway");
  const lookup = 'require("dns").promises.lookup("kubernetes.default.svc.cluster.local").then((r) => console.log(r.address))';
  assert.match(k(["exec", "browser", "--", "node", "-e", lookup]), /\d/, "a browser cannot resolve names");
  if (online) {
    assert.ok(!reaches("browser", outside, 443), "a browser still reaches the public internet");
    assert.ok(reaches("stranger", outside, 443), "the internet went away for everyone, so nothing was proven");
  }
  assert.ok(!reaches("stranger", browser, 8080), "any pod can connect to a browser");
});
