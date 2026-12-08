// Shared by the e2e scripts: the bridge's WebSocket URL, read from the served page, because a
// randomized build (tools/swasm-randomize) moves it away from `/ws`.
async function socketUrl(base) {
  const html = await (await fetch(base + '/')).text();
  const match = html.match(/<meta name="swasm-ws" content="([^"]+)"/);
  return base.replace(/^http/, 'ws') + (match ? match[1] : '/ws');
}

module.exports = { socketUrl };
