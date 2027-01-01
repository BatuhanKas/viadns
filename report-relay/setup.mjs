// Connects the relay to your Telegram bot and puts it online: node setup.mjs

import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline/promises";
import { Writable } from "node:stream";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

// Newer versions of wrangler need Node 22.
const WRANGLER = "wrangler@4.60.0";
const TELEGRAM = process.env.TELEGRAM_API ?? "https://api.telegram.org";
const ONLINE_ATTEMPTS = 20;

const folder = dirname(fileURLToPath(import.meta.url));

async function ask(question, { hidden = false } = {}) {
  const output = hidden ? new Writable({ write: (_chunk, _encoding, done) => done() }) : undefined;
  const prompt = createInterface({ input: process.stdin, output, terminal: hidden });
  prompt.on("SIGINT", () => process.exit(130));
  // Only now, because the terminal shows what is typed until the prompt is set up.
  process.stdout.write(question);
  const reply = await prompt.question("");
  prompt.close();
  if (hidden) process.stdout.write("\n");
  return reply.trim();
}

async function telegram(token, method) {
  const response = await fetch(`${TELEGRAM}/bot${token}/${method}`);
  const { ok, result, description } = await response.json();
  if (!ok) throw new Error(`Telegram says: ${description}`);
  return result;
}

async function findChat(token) {
  let offset = 0;
  for (;;) {
    const updates = await telegram(token, `getUpdates?timeout=25&offset=${offset}`);
    for (const { update_id: id, message } of updates) {
      offset = id + 1;
      if (message?.chat.type !== "private") continue;
      const { first_name: name, username } = message.chat;
      const label = username ? `${name} (@${username})` : name;
      // Anyone can write to a bot, so the first message is not always from its owner.
      const reply = await ask(`Send the reports to ${label}? [y/n] `);
      if (reply.toLowerCase().startsWith("y")) return String(message.chat.id);
    }
  }
}

function wrangler(args, options = {}) {
  const { status } = spawnSync("npx", ["--yes", WRANGLER, ...args], {
    cwd: folder,
    stdio: "inherit",
    ...options,
  });
  if (status !== 0) throw new Error(`wrangler ${args[0]} did not finish`);
}

function deploy() {
  const temporary = mkdtempSync(join(tmpdir(), "viadns-report-"));
  const log = join(temporary, "output.ndjson");
  try {
    wrangler(["deploy"], { env: { ...process.env, WRANGLER_OUTPUT_FILE_PATH: log } });
    const entries = readFileSync(log, "utf8").trim().split("\n").map((line) => JSON.parse(line));
    const address = entries.find((entry) => entry.type === "deploy")?.targets?.[0];
    if (!address) throw new Error("Cloudflare did not return an address");
    // Wrangler leaves out the scheme of workers.dev addresses.
    return new URL("/report", address.includes("://") ? address : `https://${address}`).href;
  } finally {
    rmSync(temporary, { recursive: true });
  }
}

// A new address takes a moment to work everywhere.
async function sendTestReport(address) {
  for (let attempt = 1; attempt <= ONLINE_ATTEMPTS; attempt++) {
    const response = await fetch(address, {
      method: "POST",
      body: "Test report: the relay works.",
    }).catch(() => null);
    if (response?.ok) return;
    if (response?.status === 429) await sleep(60_000);
    else await sleep(3000);
  }
  throw new Error(`no test report arrived through ${address}`);
}

async function main() {
  const token = await ask("Bot token from @BotFather (stays hidden): ", { hidden: true });
  const { username } = await telegram(token, "getMe");
  console.log(`\nOpen https://t.me/${username} and press Start, or write anything to it.`);
  const chat = await findChat(token);

  console.log("\nPutting the relay online. Cloudflare may ask you to log in.");
  const address = deploy();
  wrangler(["secret", "bulk"], {
    input: JSON.stringify({ TELEGRAM_BOT_TOKEN: token, TELEGRAM_CHAT_ID: chat }),
    stdio: ["pipe", "inherit", "inherit"],
  });

  console.log("\nSending a test report…");
  await sendTestReport(address);
  console.log(`Done, look at Telegram.\n\nReport address: ${address}`);
}

main().catch((error) => {
  console.error(`\nSetup stopped: ${error.message}`);
  process.exit(1);
});
