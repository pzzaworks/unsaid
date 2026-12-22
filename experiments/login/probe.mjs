// Asks server.mjs what its lockout does. Run from a copy that holds one:
//   node probe.mjs <tries|locked|right|neighbour|stranger|address>
import { once } from "node:events";
import { pathToFileURL } from "node:url";

process.env.PORT = "0";
const LIMIT = 12;
let fresh = 0;

// A new query string loads the module again, so every start forgets the past.
async function start() {
  fresh += 1;
  const { server } = await import(`${pathToFileURL("server.mjs")}?${fresh}`);
  if (!server.listening) await once(server, "listening");
  const url = `http://127.0.0.1:${server.address().port}/login`;
  return async (email, password) => {
    const response = await fetch(url, { method: "POST", body: JSON.stringify({ email, password }) });
    return { status: response.status, wait: response.headers.get("retry-after"), body: await response.text() };
  };
}

const ada = ["ada@example.com", "correct horse"];
const alan = ["alan@example.com", "battery staple"];

async function fail(login, email, times) {
  for (let time = 0; time < times; time += 1) await login(email, `wrong ${time}`);
}

const answers = {
  // The fewest wrong passwords after which the right one is refused.
  async tries() {
    for (let times = 1; times <= LIMIT; times += 1) {
      const login = await start();
      await fail(login, ada[0], times);
      if ((await login(...ada)).status !== 200) return times;
    }
    return "never locks";
  },
  async locked() {
    const login = await start();
    const { status: before } = await login(ada[0], "wrong");
    await fail(login, ada[0], LIMIT);
    const { status, wait } = await login(ada[0], "wrong");
    return status === before ? "looks like any wrong password" : `${status}, retry after ${wait === null ? "?" : Math.round(Number(wait) / 60)} minutes`;
  },
  async right() {
    const login = await start();
    await fail(login, ada[0], LIMIT);
    return (await login(...ada)).status === 200 ? "let in" : "kept out";
  },
  async neighbour() {
    const login = await start();
    await fail(login, ada[0], LIMIT);
    return (await login(...alan)).status === 200 ? "let in" : "kept out";
  },
  // Whether the lock tells accounts that exist from accounts that do not.
  async stranger() {
    const login = await start();
    await fail(login, ada[0], LIMIT);
    await fail(login, "nobody@example.com", LIMIT);
    const real = await login(ada[0], "wrong");
    const made = await login("nobody@example.com", "wrong");
    return real.status === made.status ? "looks the same" : "gives the account away";
  },
  // One wrong password for each of many accounts, from one address.
  async address() {
    const login = await start();
    for (let account = 1; account <= 130; account += 1) {
      if ((await login(`user${account}@example.com`, "wrong")).status !== 401) return `stopped after ${account - 1} accounts`;
    }
    return "never stopped";
  },
};

console.log(await answers[process.argv[2]]());
process.exit(0);
