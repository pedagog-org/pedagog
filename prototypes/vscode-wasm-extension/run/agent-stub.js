// Test stub standing in for the agent sidecar; not part of the extension.
// Run with code-server's bundled Node in a second container of the same pod.
const http = require("http");
let n = 0;
http
  .createServer((req, res) => {
    n += 1;
    console.log(`${new Date().toISOString()} agent-stub #${n} ${req.method} ${req.url} ua=${req.headers["user-agent"]}`);
    res.end(`pong #${n}`);
  })
  .listen(7777, "127.0.0.1", () => console.log("agent-stub listening on 127.0.0.1:7777"));
