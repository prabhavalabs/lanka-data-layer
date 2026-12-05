import { test } from "node:test";
import assert from "node:assert/strict";
import { buildApp, V1_DEPRECATION, V1_SUNSET } from "../src/app.ts";
import { buildFixtureDb } from "./fixture.ts";
import { readJson } from "./helpers.ts";

const db = buildFixtureDb();
const app = buildApp(db);

function assertDeprecated(res: Response): void {
  assert.equal(res.headers.get("Deprecation"), V1_DEPRECATION);
  assert.equal(res.headers.get("Sunset"), V1_SUNSET);
  const link = res.headers.get("Link") ?? "";
  assert.match(link, /<\/v2>; rel="successor-version"/);
  assert.match(link, /rel="deprecation"/);
}

test("every /v1 response announces the deprecation and the successor", async () => {
  assertDeprecated(await app.request("/v1/health"));
  assertDeprecated(await app.request("/v1/datasets"));
});

test("errors and 304s carry the deprecation headers too", async () => {
  assertDeprecated(await app.request("/v1/no-such-route"));
  const first = await app.request("/v1/datasets");
  const etag = first.headers.get("ETag");
  assert.ok(etag);
  const again = await app.request("/v1/datasets", { headers: { "If-None-Match": etag } });
  assert.equal(again.status, 304);
  assertDeprecated(again);
});

test("the v1 envelope itself is unchanged (frozen)", async () => {
  const body = await readJson(await app.request("/v1/health"));
  assert.deepEqual(Object.keys(body).sort(), ["message", "meta", "payload", "success"]);
});
