// srt 프록시에 호스트 바이트를 그대로 보낸다 (bot-guard #14). curl은 널 바이트나 줄바꿈이 든 호스트를 보내지 못한다.
// 사용: node sandbox-connect.mjs <socks|connect> <JSON 문자열로 적은 호스트> <포트>
// 표준 출력에 접속됨, 거부, 응답:<코드>, 끊김, 시간초과, 오류:<코드>, 인증실패 가운데 하나를 찍는다.
import net from 'node:net';

const [mode, encodedHost, port] = process.argv.slice(2);
if (mode !== 'socks' && mode !== 'connect') throw new Error(`알 수 없는 방식: ${mode}`);
const host = JSON.parse(encodedHost);
const proxyVar = mode === 'socks' ? 'ALL_PROXY' : 'HTTPS_PROXY';
if (!process.env[proxyVar]) throw new Error(`${proxyVar}가 없습니다`);
const proxy = new URL(process.env[proxyVar]);
const user = decodeURIComponent(proxy.username);
const password = decodeURIComponent(proxy.password);

const socket = net.connect({ host: proxy.hostname, port: Number(proxy.port) });
let done = false;
function finish(result) {
  if (done) return;
  done = true;
  console.log(result);
  socket.destroy();
}
socket.setTimeout(15000, () => finish('시간초과'));
socket.on('error', (error) => finish(`오류:${error.code}`));
socket.on('close', () => finish('끊김'));

let received = Buffer.alloc(0);
let onData;
socket.on('data', (chunk) => {
  received = Buffer.concat([received, chunk]);
  onData();
});

function socks() {
  const field = (text) => {
    const bytes = Buffer.from(text);
    return Buffer.concat([Buffer.from([bytes.length]), bytes]);
  };
  const request = () => {
    received = Buffer.alloc(0);
    const portBytes = Buffer.alloc(2);
    portBytes.writeUInt16BE(Number(port));
    socket.write(Buffer.concat([Buffer.from([5, 1, 0, 3]), field(host), portBytes]));
    onData = () => {
      if (received.length < 2) return;
      const code = received[1];
      finish(code === 0 ? '접속됨' : code === 2 ? '거부' : `응답:${code}`);
    };
  };
  const method = user ? 2 : 0;
  socket.write(Buffer.from([5, 1, method]));
  onData = () => {
    if (received.length < 2) return;
    if (received[1] !== method) return finish('인증실패');
    if (method === 0) return request();
    received = Buffer.alloc(0);
    socket.write(Buffer.concat([Buffer.from([1]), field(user), field(password)]));
    onData = () => {
      if (received.length < 2) return;
      if (received[1] !== 0) return finish('인증실패');
      request();
    };
  };
}

function connect() {
  const target = `${host}:${port}`;
  const lines = [`CONNECT ${target} HTTP/1.1`, `Host: ${target}`];
  if (user) {
    const basic = Buffer.from(`${user}:${password}`).toString('base64');
    lines.push(`Proxy-Authorization: Basic ${basic}`);
  }
  socket.write(`${lines.join('\r\n')}\r\n\r\n`);
  onData = () => {
    const status = /^HTTP\/1\.[01] (\d{3})/.exec(received.toString('latin1'));
    if (!status) return;
    const code = Number(status[1]);
    if (code === 200) finish('접속됨');
    else if (code === 403) finish('거부');
    else if (code === 407) finish('인증실패');
    else finish(`응답:${code}`);
  };
}

socket.on('connect', mode === 'socks' ? socks : connect);
