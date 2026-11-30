import type { Server } from "node:http";
import type { Connect, Plugin } from "vite";
import { attachControl, createState, handle } from "./server.ts";

/** Serves a fake Hearth gateway (/api, MJPEG, take-control WS) from Vite's dev and preview servers. */
export function hearthMock(): Plugin {
  const state = createState();
  const middleware: Connect.NextHandleFunction = (req, res, next) => {
    handle(state, req, res)
      .then((handled) => {
        if (!handled) next();
      })
      .catch((e: unknown) => {
        if (!res.headersSent) {
          res.statusCode = 500;
          res.setHeader("content-type", "application/json");
          res.end(JSON.stringify({ error: { code: "mock", message: String(e) } }));
        }
      });
  };
  return {
    name: "hearth-mock-api",
    configureServer(server) {
      server.middlewares.use(middleware);
      if (server.httpServer) attachControl(state, server.httpServer as Server);
    },
    configurePreviewServer(server) {
      server.middlewares.use(middleware);
      attachControl(state, server.httpServer as Server);
    },
  };
}
