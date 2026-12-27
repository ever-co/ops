#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// A webhook receiver for the outbound-webhooks e2e (tools/e2e/webhooks.mjs): an HTTPS server that records every
// delivery (path, the Standard Webhooks headers, the exact body) and answers 204, plus a plain-HTTP read-back of what
// it received. Proof infrastructure only — never deploy it.
//
// Env: SINK_KEY, SINK_CERT (PEM, a certificate for the sink's host name the instance trusts through SSL_CERT_FILE),
// SINK_HTTPS_PORT (8443), SINK_READ_PORT (8080).
import { readFileSync } from "node:fs";
import http from "node:http";
import https from "node:https";

const received = [];
const tls = { key: readFileSync(process.env.SINK_KEY), cert: readFileSync(process.env.SINK_CERT) };

https
  .createServer(tls, (req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      received.push({
        path: req.url,
        method: req.method,
        headers: {
          "content-type": req.headers["content-type"],
          "webhook-id": req.headers["webhook-id"],
          "webhook-timestamp": req.headers["webhook-timestamp"],
          "webhook-signature": req.headers["webhook-signature"],
          "user-agent": req.headers["user-agent"],
        },
        body: Buffer.concat(chunks).toString("utf8"),
      });
      res.writeHead(204).end();
    });
  })
  .listen(Number(process.env.SINK_HTTPS_PORT ?? 8443));

http
  .createServer((_req, res) => {
    res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(received));
  })
  .listen(Number(process.env.SINK_READ_PORT ?? 8080));

console.log("webhook sink: https 8443, read-back 8080");
