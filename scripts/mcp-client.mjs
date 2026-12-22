// 공식 MCP 클라이언트로 bot-guard mcp를 띄워 결과를 JSON 한 줄로 찍는다 (bot-guard #19)
// 사용: node mcp-client.mjs <클라이언트를 설치한 디렉터리> <bot-guard> <도구 프록시 포트> <list|call>
// HTTP_PROXY가 있으면 서버에 넘긴다. SDK는 이 변수를 물려주지 않는다.
import { createRequire } from 'node:module';

const [packages, botGuard, port, command] = process.argv.slice(2);
if (command !== 'list' && command !== 'call') throw new Error(`알 수 없는 명령: ${command}`);
const require = createRequire(`${packages}/`);
const { Client } = require('@modelcontextprotocol/client');
const { StdioClientTransport } = require('@modelcontextprotocol/client/stdio');

const { HTTP_PROXY } = process.env;
const client = new Client(
  { name: 'bot-guard-test', version: '0.0.0' },
  { versionNegotiation: { mode: { pin: '2026-07-28' } } },
);
await client.connect(
  new StdioClientTransport({
    command: botGuard,
    args: ['mcp', '--connect', `127.0.0.1:${port}`],
    env: HTTP_PROXY ? { HTTP_PROXY } : {},
  }),
);
if (command === 'list') {
  const { tools } = await client.listTools();
  console.log(
    JSON.stringify(tools.map(({ name, annotations }) => [name, annotations?.readOnlyHint])),
  );
} else {
  const { isError, content } = await client.callTool({
    name: 'get_item',
    arguments: { number: 1 },
  });
  console.log(JSON.stringify([isError, ...content.map(({ text }) => text)]));
}
await client.close();
