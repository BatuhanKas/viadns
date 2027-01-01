// Passes problem reports on to a Telegram chat, so that people can send one without an account
// and the address of the chat stays out of the public source code of ViaDNS.

const MAX_REPORT_BYTES = 3000;

export default {
  async fetch(request, env) {
    if (request.method !== "POST" || new URL(request.url).pathname !== "/report") {
      return answer(404, "not found");
    }
    const { success } = await env.SENDER_LIMIT.limit({ key: sender(request) });
    if (!success || !(await env.TOTAL_LIMIT.limit({ key: "all" })).success) {
      return answer(429, "too many reports, try again in a minute");
    }

    const report = await readReport(request);
    if (report === null) return answer(413, "the report is too long");
    if (!report) return answer(400, "the report is empty");

    const provider = request.cf?.asOrganization ?? "unknown";
    const country = request.cf?.country ?? "unknown";
    const sent = await sendMessage(env, `Provider: ${provider} (${country})\n${report}`);
    return sent ? answer(200, "sent") : answer(502, "the report could not be delivered");
  },
};

// Only used for counting, never stored or passed on. One IPv6 user has a whole /64 network.
function sender(request) {
  const address = request.headers.get("CF-Connecting-IP") ?? "unknown";
  return address.includes(":") ? address.split(":").slice(0, 4).join(":") : address;
}

// Stops reading at the limit instead of trusting the length the sender claims.
async function readReport(request) {
  const decoder = new TextDecoder();
  let text = "";
  let size = 0;
  for await (const chunk of request.body ?? []) {
    size += chunk.byteLength;
    if (size > MAX_REPORT_BYTES) return null;
    text += decoder.decode(chunk, { stream: true });
  }
  return (text + decoder.decode()).trim();
}

async function sendMessage(env, text) {
  try {
    const response = await fetch(
      `https://api.telegram.org/bot${env.TELEGRAM_BOT_TOKEN}/sendMessage`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          chat_id: env.TELEGRAM_CHAT_ID,
          text,
          link_preview_options: { is_disabled: true },
        }),
      },
    );
    return response.ok;
  } catch {
    return false;
  }
}

function answer(status, text) {
  return new Response(`${text}\n`, { status });
}
