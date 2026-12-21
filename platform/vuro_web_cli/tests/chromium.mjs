// SPDX-License-Identifier: Apache-2.0
// The DevTools binary pipe avoids a network listener or test-server dependency.
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';

function chromiumPath() {
  if (process.env.CHROMIUM_BIN) return process.env.CHROMIUM_BIN;
  const cache = join(homedir(), 'Library/Caches/ms-playwright');
  if (existsSync(cache)) {
    for (const dir of readdirSync(cache).filter(d => /^chromium-\d+$/.test(d)).sort().reverse()) {
      for (const name of ['Google Chrome for Testing','Chromium']) {
        const file = join(cache, dir, 'chrome-mac-arm64', name+'.app', 'Contents/MacOS', name);
        if (existsSync(file)) return file;
      }
    }
  }
  return '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
}

export async function evaluate(fn, payload) {
  for (const key of ['http_proxy','https_proxy','all_proxy','HTTP_PROXY','HTTPS_PROXY','ALL_PROXY']) {
    delete process.env[key];
  }
  const profile = mkdtempSync(join(tmpdir(), 'vuro-chrome-'));
  const chrome = spawn(chromiumPath(), [
    '--headless=new','--enable-gpu','--use-gl=angle','--use-angle=metal','--enable-webgl',
    '--ignore-gpu-blocklist','--disable-background-networking','--disable-component-update',
    '--no-first-run','--no-default-browser-check','--remote-debugging-pipe',
    '--user-data-dir='+profile,'about:blank',
  ], {stdio:['ignore','ignore','pipe','pipe','pipe']});
  let log='', chunk='', id=0, ended=false;
  const pending = new Map();
  chrome.stderr.on('data',data=>{log=(log+data).slice(-4096);});
  function rejectAll(error) {
    for (const p of pending.values()) p.reject(error);
    pending.clear();
  }
  const closed=new Promise(resolve=>chrome.once('close',code=>{
    ended=true;
    rejectAll(new Error('Chromium exited '+code+' '+log));
    resolve();
  }));
  chrome.once('error',rejectAll);
  chrome.stdio[3].on('error',rejectAll);
  chrome.stdio[4].setEncoding('utf8');
  chrome.stdio[4].on('data',data=>{
    chunk+=data;
    let end;
    while ((end=chunk.indexOf('\0'))>=0) {
      const msg=JSON.parse(chunk.slice(0,end));
      chunk=chunk.slice(end+1);
      const p=pending.get(msg.id);
      if (!p) continue;
      pending.delete(msg.id);
      if (msg.error) p.reject(new Error(msg.error.message));
      else p.resolve(msg.result);
    }
  });
  function send(method, params={}, sessionId) {
    return new Promise((resolve,reject)=>{
      if (ended) return reject(new Error('Chromium already closed'));
      pending.set(++id,{resolve,reject});
      chrome.stdio[3].write(JSON.stringify({method,params,id,sessionId})+'\0');
    });
  }
  const timer=setTimeout(()=>chrome.kill('SIGKILL'),90000);
  try {
    const version=await send('Browser.getVersion');
    const {targetId}=await send('Target.createTarget',{url:'about:blank'});
    const {sessionId}=await send('Target.attachToTarget',{targetId,flatten:true});
    const {result,exceptionDetails}=await send('Runtime.evaluate',{
      expression:'('+fn.toString()+')('+JSON.stringify(payload)+')',
      returnByValue:true,awaitPromise:true,
    },sessionId);
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    if (result.subtype==='error' || !result.value) throw new Error(result.description ?? 'no oracle result');
    return {browser:version.product,...result.value};
  } finally {
    if (!ended) {
      const force=setTimeout(()=>chrome.kill('SIGKILL'),2000);
      await send('Browser.close').catch(()=>{});
      await closed;
      clearTimeout(force);
    }
    clearTimeout(timer);
    rmSync(profile,{recursive:true,force:true,maxRetries:5});
  }
}
