import { promises as fs } from "node:fs";
let input = "";
for await (const chunk of process.stdin) input += chunk;
const request = JSON.parse(input);
const bytes = Buffer.from("ID3fixtureaudio");
// The transfer outlasts the fixture's one-second idle limit without stalling.
for (let offset = 0; offset < bytes.length; offset += 3) {
  await fs.appendFile("song.mp3", bytes.subarray(offset, offset + 3));
  await new Promise(resolve => setTimeout(resolve, 300));
}
process.stdout.write(JSON.stringify({
  version: request.version,
  operation_id: request.operation_id,
  attempt: request.attempt,
  event: { type: "completed", artifacts: [{ path: "song.mp3", size_bytes: bytes.length, media_type: "audio/mpeg" }] }
}) + "\n");
