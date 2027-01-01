import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";

import worker from "./worker.js";

const realFetch = globalThis.fetch;
let messages;
let telegramStatus;

beforeEach(() => {
  messages = [];
  telegramStatus = 200;
  globalThis.fetch = async (url, options) => {
    messages.push({ url, ...JSON.parse(options.body) });
    return new Response("{}", { status: telegramStatus });
  };
});
afterEach(() => {
  globalThis.fetch = realFetch;
});

function limiter(limit) {
  const counts = new Map();
  return {
    async limit({ key }) {
      counts.set(key, (counts.get(key) ?? 0) + 1);
      return { success: counts.get(key) <= limit };
    },
  };
}

function environment() {
  return {
    TELEGRAM_BOT_TOKEN: "token",
    TELEGRAM_CHAT_ID: "42",
    SENDER_LIMIT: limiter(3),
    TOTAL_LIMIT: limiter(20),
  };
}

function send(env, body, { path = "/report", method = "POST", address = "203.0.113.7" } = {}) {
  const request = new Request(`https://relay.test${path}`, {
    method,
    body: method === "POST" ? body : undefined,
    headers: { "CF-Connecting-IP": address },
  });
  request.cf = { asOrganization: "Example Telecom", country: "TR" };
  return worker.fetch(request, env);
}

test("passes a report on with the provider but without the address", async () => {
  const response = await send(environment(), "ViaDNS: 1.2.13\nişte böyle");
  assert.equal(response.status, 200);
  assert.equal(messages.length, 1);
  assert.equal(messages[0].url, "https://api.telegram.org/bottoken/sendMessage");
  assert.equal(messages[0].chat_id, "42");
  assert.equal(messages[0].text, "Provider: Example Telecom (TR)\nViaDNS: 1.2.13\nişte böyle");
  assert.ok(!JSON.stringify(messages).includes("203.0.113.7"));
});

test("refuses anything that is not a report", async () => {
  assert.equal((await send(environment(), "", { method: "GET" })).status, 404);
  assert.equal((await send(environment(), "text", { path: "/" })).status, 404);
  assert.equal((await send(environment(), " \n ")).status, 400);
  assert.equal((await send(environment(), "a".repeat(3001))).status, 413);
  assert.equal(messages.length, 0);
});

test("limits one sender without blocking others", async () => {
  const env = environment();
  for (const expected of [200, 200, 200, 429]) {
    assert.equal((await send(env, "report")).status, expected);
  }
  assert.equal((await send(env, "report", { address: "198.51.100.1" })).status, 200);
});

test("counts an IPv6 network as one sender", async () => {
  const env = environment();
  const statuses = [];
  for (const end of [1, 2, 3, 4]) {
    const address = `2001:db8:1:2:aaaa:bbbb:cccc:${end}`;
    statuses.push((await send(env, "report", { address })).status);
  }
  assert.deepEqual(statuses, [200, 200, 200, 429]);
});

test("says so when Telegram does not accept the message", async () => {
  telegramStatus = 401;
  assert.equal((await send(environment(), "report")).status, 502);
});
