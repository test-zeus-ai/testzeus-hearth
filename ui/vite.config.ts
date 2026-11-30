/// <reference types="vitest/config" />
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { hearthMock } from "./mock/plugin.ts";

// HEARTH_API=http://localhost:8080 sends /api to a real gateway instead of the mock.
const target = process.env.HEARTH_API;

export default defineConfig({
  base: "./",
  plugins: [react(), ...(target ? [] : [hearthMock()])],
  server: target
    ? { proxy: { "/api": { target, changeOrigin: true, ws: true }, "/playwright": { target, ws: true } } }
    : undefined,
  build: {
    outDir: "dist",
    assetsDir: "assets",
    sourcemap: false,
    target: "es2022",
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.{ts,tsx}"],
    setupFiles: ["./src/test-setup.ts"],
    css: false,
  },
});
