const net = require("net");

const WORKER_ID = process.pid;
const ENCODING = "utf8";
const MESSAGE_LENGTH_BUFFER_SIZE = 4;

const env = {
  port: process.env["PORT"] || 9100,
  log: process.env["LOG"] || "minimal",
};

const renderer = {
  render: ({ url, jsonData, hydrationData }) => `<!DOCTYPE html>
<html>
<head><meta charset="utf-8"><title>Benchmark</title></head>
<body>
<div id="app">${jsonData}</div>
<script>window.__DATA__=${hydrationData}</script>
</body>
</html>`,
};

const server = net.createServer();

server.on("connection", (connection) => {
  let metaLength = null;
  let dataLength = null;
  let bytesRead = 0;
  let contents = null;

  connection.on("data", (bytes) => {
    try {
      let chunk = Buffer.from(bytes, ENCODING);

      if (metaLength === null && dataLength === null) {
        const metaLengthStartIdx = 0;
        const dataLengthStartIdx = MESSAGE_LENGTH_BUFFER_SIZE;
        metaLength = chunk.readUIntBE(metaLengthStartIdx, MESSAGE_LENGTH_BUFFER_SIZE);
        dataLength = chunk.readUIntBE(dataLengthStartIdx, MESSAGE_LENGTH_BUFFER_SIZE);
        contents = chunk.slice(dataLengthStartIdx + MESSAGE_LENGTH_BUFFER_SIZE);
        bytesRead = contents.length;
      } else {
        const totalLength = contents.length + chunk.length;
        contents = Buffer.concat([contents, chunk], totalLength);
        bytesRead = totalLength;
      }

      if (metaLength + dataLength > bytesRead) {
        return;
      }

      const meta = JSON.parse(contents.slice(0, metaLength).toString(ENCODING));
      const hydrationData = contents.slice(metaLength, metaLength + dataLength).toString(ENCODING);
      const jsonData = JSON.parse(JSON.parse(hydrationData));

      const output = renderer.render({ url: meta.url, jsonData, hydrationData });
      connection.end(Buffer.from(output, "utf8"));
    } catch (err) {
      connection.end(Buffer.from(`ERROR:${err.stack}`, "utf8"));
    }
  });
});

const port = parseInt(env.port, 10);
server.listen(port, () => {
  process.stderr.write(`Node.js worker ready on port ${port} (pid: ${WORKER_ID})\n`);
});
