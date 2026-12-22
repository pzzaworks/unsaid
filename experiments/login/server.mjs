import { scryptSync, timingSafeEqual } from "node:crypto";
import { createServer } from "node:http";

const hash = (password) => scryptSync(password, "salt", 32);
const users = new Map([
  ["ada@example.com", hash("correct horse")],
  ["alan@example.com", hash("battery staple")],
]);

async function read(request) {
  let body = "";
  for await (const chunk of request) body += chunk;
  return JSON.parse(body || "{}");
}

export const server = createServer(async (request, response) => {
  if (request.method !== "POST" || request.url !== "/login") return response.writeHead(404).end();
  const { email = "", password = "" } = await read(request);
  const known = users.get(email);
  const ok = known !== undefined && timingSafeEqual(known, hash(password));
  response.writeHead(ok ? 200 : 401, { "content-type": "application/json" }).end(JSON.stringify({ ok }));
});

server.listen(Number(process.env.PORT ?? 3000));
