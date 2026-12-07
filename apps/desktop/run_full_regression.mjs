import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import os from 'node:os';

const DIST_DIR = path.resolve('dist');
const PORT = 8765;
const CHROME_PORT = 9444;

let endpointDelayMs = 0;

// Mock server state
let mockState = {
  models: [
    { model_hash: 'm1', sort_order: 1, display_name: 'Claude Sonnet 4', type: 'anthropic', base_url: 'https://api.anthropic.com', model_id: 'claude-3-7-sonnet' },
    { model_hash: 'm2', sort_order: 2, display_name: 'GPT-5.2', type: 'openai', base_url: 'https://api.openai.com', model_id: 'gpt-5.2' }
  ],
  license: {
    status: 'inactive',
    activated: false,
    license_code_masked: '',
    access_token_expires_at: null,
    refresh_token_expires_at: null,
    synced_at_ms: null,
    poll_interval_seconds: 60,
    data: {
      announcement: '欢迎使用 Cursor Way 2.0.1！系统运行稳定。',
      notice_title: '版本 2.0.1 上线公告',
      after_sale_detail: '售后支持微信 / Telegram 客服',
      total_amount: 100,
      used_amount: 12.5,
      remaining_amount: 87.5,
      usage_percent: 12.5,
      model_groups: [{ group_name: '默认分组', model_count: 5 }]
    }
  },
  cursorHarness: {
    platform: 'windows',
    ca: 'ready',
    configured_models: 2,
    enabled_models: 2,
    integration: 'enabled',
    settings_applied: false,
    proxy_url: null,
    ca_install_command: null
  },
  overview: {
    metrics: {
      llm_calls: 142,
      successful_calls: 140,
      failed_calls: 2,
      token_usage: 124500,
      prompt_tokens: 100000,
      input_tokens: 18000,
      cache_read_tokens: 82000,
      cache_write_tokens: 10000,
      output_tokens: 14500
    },
    token_usage_granularity: 'day',
    token_usage_series: []
  },
  ports: { proxy_port: 0, service_port: 0 },
  pricing: { input_per_million: 5, output_per_million: 25, cache_read_per_million: 0.5, cache_write_per_million: 6.25 },
  plugins: [],
  pluginRuntime: null,
  detailed: false,
  apiCalls: []
};

function resetState() {
  endpointDelayMs = 0;
  mockState.models = [
    { model_hash: 'm1', sort_order: 1, display_name: 'Claude Sonnet 4', type: 'anthropic', base_url: 'https://api.anthropic.com', model_id: 'claude-3-7-sonnet' },
    { model_hash: 'm2', sort_order: 2, display_name: 'GPT-5.2', type: 'openai', base_url: 'https://api.openai.com', model_id: 'gpt-5.2' }
  ];
  mockState.license = {
    status: 'inactive',
    activated: false,
    license_code_masked: '',
    access_token_expires_at: null,
    refresh_token_expires_at: null,
    synced_at_ms: null,
    poll_interval_seconds: 60,
    data: {
      announcement: '欢迎使用 Cursor Way 2.0.1！系统运行稳定。',
      notice_title: '版本 2.0.1 上线公告',
      after_sale_detail: '售后支持微信 / Telegram 客服',
      total_amount: 100,
      used_amount: 12.5,
      remaining_amount: 87.5,
      usage_percent: 12.5,
      model_groups: [{ group_name: '默认分组', model_count: 5 }]
    }
  };
  mockState.cursorHarness = {
    platform: 'windows',
    ca: 'ready',
    configured_models: 2,
    enabled_models: 2,
    integration: 'enabled',
    settings_applied: false,
    proxy_url: null,
    ca_install_command: null
  };
  mockState.apiCalls = [];
}

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.ttf': 'font/ttf',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml'
};

function startServer() {
  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      const url = new URL(req.url, `http://127.0.0.1:${PORT}`);
      let pathname = url.pathname;

      if (pathname.includes('/api/')) {
        mockState.apiCalls.push({ method: req.method, path: pathname });
      }

      // Test delay control
      if (pathname === '/__byok-api__/__test__/delay') {
        let body = '';
        req.on('data', chunk => body += chunk);
        req.on('end', () => {
          const { delay } = JSON.parse(body || '{}');
          endpointDelayMs = delay || 0;
          res.end(JSON.stringify({ ok: true, delay: endpointDelayMs }));
        });
        return;
      }

      // API Endpoints
      if (pathname.startsWith('/__byok-api__/api/')) {
        const sub = pathname.replace('/__byok-api__/api', '');
        res.setHeader('Content-Type', 'application/json; charset=utf-8');

        if (sub === '/models' && req.method === 'GET') {
          res.end(JSON.stringify(mockState.models));
          return;
        }
        if (sub === '/overview' && req.method === 'GET') {
          res.end(JSON.stringify(mockState.overview));
          return;
        }
        if (sub === '/llm-calls' && req.method === 'GET') {
          res.end(JSON.stringify([]));
          return;
        }
        if (sub === '/harness/cursor/status' && req.method === 'GET') {
          res.end(JSON.stringify(mockState.cursorHarness));
          return;
        }
        if (sub === '/harness/cursor/enabled' && req.method === 'PUT') {
          let body = '';
          req.on('data', chunk => body += chunk);
          req.on('end', () => {
            const data = JSON.parse(body || '{}');
            const delay = endpointDelayMs;
            setTimeout(() => {
              mockState.cursorHarness.settings_applied = Boolean(data.enabled);
              res.end(JSON.stringify(mockState.cursorHarness));
            }, delay);
          });
          return;
        }
        if (sub === '/settings/observability') {
          res.end(JSON.stringify({ detailed: mockState.detailed }));
          return;
        }
        if (sub === '/settings/ports') {
          res.end(JSON.stringify(mockState.ports));
          return;
        }
        if (sub === '/settings/pricing') {
          res.end(JSON.stringify(mockState.pricing));
          return;
        }
        if (sub === '/plugins') {
          res.end(JSON.stringify(mockState.plugins));
          return;
        }
        if (sub === '/plugins/runtime') {
          res.end(JSON.stringify(mockState.pluginRuntime));
          return;
        }
        if (sub === '/license' && req.method === 'GET') {
          res.end(JSON.stringify(mockState.license));
          return;
        }
        if (sub === '/license/activate' && req.method === 'POST') {
          let body = '';
          req.on('data', chunk => body += chunk);
          req.on('end', () => {
            const { code } = JSON.parse(body || '{}');
            const delay = endpointDelayMs;
            setTimeout(() => {
              if (!code || code === 'INVALID_KEY') {
                res.statusCode = 400;
                res.end(JSON.stringify({ message: '激活码无效或已过期' }));
                return;
              }
              mockState.license.status = 'active';
              mockState.license.activated = true;
              mockState.license.license_code_masked = `${code.slice(0, 4)}****${code.slice(-4)}`;
              mockState.license.access_token_expires_at = '2026-10-01 12:00:00';
              res.end(JSON.stringify(mockState.license));
            }, delay);
          });
          return;
        }
        if (sub === '/license/sync' && req.method === 'POST') {
          const delay = endpointDelayMs;
          setTimeout(() => {
            mockState.license.synced_at_ms = Date.now();
            res.end(JSON.stringify(mockState.license));
          }, delay);
          return;
        }
        if (sub === '/license/logout' && req.method === 'POST') {
          mockState.license.status = 'inactive';
          mockState.license.activated = false;
          mockState.license.license_code_masked = '';
          res.end(JSON.stringify(mockState.license));
          return;
        }
        if (sub === '/license/unbind' && req.method === 'POST') {
          let body = '';
          req.on('data', chunk => body += chunk);
          req.on('end', () => {
            const { code } = JSON.parse(body || '{}');
            if (code === 'WRONG_CODE') {
              res.statusCode = 400;
              res.end(JSON.stringify({ message: '解绑失败：激活码不正确' }));
              return;
            }
            mockState.license.status = 'inactive';
            mockState.license.activated = false;
            mockState.license.license_code_masked = '';
            res.end(JSON.stringify(mockState.license));
          });
          return;
        }

        res.statusCode = 200;
        res.end(JSON.stringify({}));
        return;
      }

      // Static files
      if (pathname === '/' || pathname === '/__byok-api__/' || pathname === '/__byok-api__/index.html') {
        const content = fs.readFileSync(path.join(DIST_DIR, 'index.html'));
        res.setHeader('Content-Type', 'text/html; charset=utf-8');
        res.end(content);
        return;
      }

      if (pathname.startsWith('/__byok-api__/assets/')) {
        const rel = pathname.replace('/__byok-api__/assets/', '');
        const filePath = path.join(DIST_DIR, 'assets', rel);
        if (fs.existsSync(filePath)) {
          const ext = path.extname(filePath);
          res.setHeader('Content-Type', MIME[ext] || 'application/octet-stream');
          res.end(fs.readFileSync(filePath));
          return;
        }
      }

      res.statusCode = 404;
      res.end('Not found');
    });

    server.listen(PORT, '127.0.0.1', () => {
      resolve(server);
    });
  });
}

class CDPClient {
  constructor(ws) {
    this.ws = ws;
    this.id = 1;
    this.callbacks = new Map();
    this.events = [];
    this.consoleErrors = [];

    ws.onmessage = (event) => {
      const msg = JSON.parse(event.data);
      if (msg.id && this.callbacks.has(msg.id)) {
        const { resolve, reject } = this.callbacks.get(msg.id);
        this.callbacks.delete(msg.id);
        if (msg.error) reject(msg.error);
        else resolve(msg.result);
      } else if (msg.method) {
        this.events.push(msg);
        if (msg.method === 'Runtime.consoleAPICalled' && msg.params.type === 'error') {
          this.consoleErrors.push(msg.params.args.map(a => a.value || a.description).join(' '));
        }
        if (msg.method === 'Runtime.exceptionThrown') {
          this.consoleErrors.push(msg.params.exceptionDetails.text + ' ' + (msg.params.exceptionDetails.exception?.description || ''));
        }
      }
    };
  }

  send(method, params = {}) {
    return new Promise((resolve, reject) => {
      const id = this.id++;
      this.callbacks.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
}

async function setServerDelay(delay) {
  await fetch(`http://127.0.0.1:${PORT}/__byok-api__/__test__/delay`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ delay })
  });
}

async function runTests() {
  const server = await startServer();
  console.log(`[Server] Static & Mock API server listening on http://127.0.0.1:${PORT}/__byok-api__/`);

  const chromePath = 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe';
  const userDataDir = path.join(os.tmpdir(), 'chrome-reg-' + Date.now());
  fs.mkdirSync(userDataDir, { recursive: true });

  const chrome = spawn(chromePath, [
    '--headless=new',
    `--remote-debugging-port=${CHROME_PORT}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-gpu',
    `--user-data-dir=${userDataDir}`,
    'about:blank'
  ]);

  await new Promise(r => setTimeout(r, 1000));

  const verRes = await fetch(`http://127.0.0.1:${CHROME_PORT}/json/version`);
  const verData = await verRes.json();
  const ws = new WebSocket(verData.webSocketDebuggerUrl);

  await new Promise((resolve, reject) => {
    ws.onopen = resolve;
    ws.onerror = reject;
  });

  const cdp = new CDPClient(ws);
  await cdp.send('Target.setDiscoverTargets', { discover: true });

  const { targetId } = await cdp.send('Target.createTarget', { url: `http://127.0.0.1:${PORT}/__byok-api__/` });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });

  const page = {
    send(method, params = {}) {
      return new Promise((resolve, reject) => {
        const id = cdp.id++;
        cdp.callbacks.set(id, { resolve, reject });
        cdp.ws.send(JSON.stringify({ id, sessionId, method, params }));
      });
    },
    async eval(expression) {
      const res = await this.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
      if (res.exceptionDetails) {
        throw new Error(`Eval error: ${res.exceptionDetails.text}`);
      }
      return res.result?.value;
    }
  };

  await page.send('Runtime.enable');
  await page.send('Page.enable');
  await page.send('DOM.enable');

  const dimensions = [
    { name: '306×659', width: 306, height: 659 },
    { name: '322×668', width: 322, height: 668 },
    { name: '1100×720', width: 1100, height: 720 },
    { name: '1280×800', width: 1280, height: 800 }
  ];

  const results = [];

  for (const dim of dimensions) {
    console.log(`\n======================================================`);
    console.log(`Testing Dimension: ${dim.name} (${dim.width}x${dim.height})`);
    console.log(`======================================================`);

    await page.send('Emulation.setDeviceMetricsOverride', {
      width: dim.width,
      height: dim.height,
      deviceScaleFactor: 1,
      mobile: false
    });

    resetState();

    // 1. Scenario 1: First start, legal agreement not accepted
    {
      await page.eval(`
        localStorage.clear();
        location.reload();
      `);
      await new Promise(r => setTimeout(r, 1200));

      const r1 = await page.eval(`(() => {
        const modal = document.querySelector('[role="alertdialog"]');
        const title = modal ? modal.querySelector('header')?.innerText : null;
        const submitBtn = modal ? Array.from(modal.querySelectorAll('button')).find(b => b.innerText.includes('同意')) : null;
        const rejectBtn = modal ? Array.from(modal.querySelectorAll('button')).find(b => b.innerText.includes('拒绝')) : null;
        const checkbox = modal ? modal.querySelector('input[type="checkbox"]') : null;

        const overflow = document.documentElement.scrollWidth > document.documentElement.clientWidth;

        return {
          modalVisible: Boolean(modal && modal.offsetWidth > 0),
          title: title?.trim(),
          submitDisabled: submitBtn?.disabled,
          rejectEnabled: rejectBtn && !rejectBtn.disabled,
          checkboxFound: Boolean(checkbox),
          overflow
        };
      })()`);

      const pass = r1.modalVisible && r1.submitDisabled && r1.rejectEnabled && !r1.overflow;
      results.push({ dim: dim.name, scenario: '1. 首次启动，未同意用户协议', pass, details: r1 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 1. 首次启动协议弹窗:`, r1);
    }

    // 2. Scenario 2: Legal agreement text scrollable
    {
      const r2 = await page.eval(`(() => {
        const viewport = document.querySelector('[role="alertdialog"] div[class*="viewport"]');
        if (!viewport) return { scrollable: false };
        const scrollHeight = viewport.scrollHeight;
        const clientHeight = viewport.clientHeight;
        viewport.scrollTop = 120;
        const scrolled = viewport.scrollTop;
        return {
          hasOverflow: scrollHeight > clientHeight,
          scrollHeight,
          clientHeight,
          scrolled: scrolled > 0
        };
      })()`);
      const pass = r2.hasOverflow ? r2.scrolled : (r2.clientHeight >= r2.scrollHeight);
      results.push({ dim: dim.name, scenario: '2. 用户协议正文向下滚动', pass, details: r2 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 2. 协议正文向下滚动:`, r2);
    }

    // 3. Scenario 3: Check agreement checkbox
    {
      const r3 = await page.eval(`(() => {
        const checkbox = document.querySelector('[role="alertdialog"] input[type="checkbox"]');
        if (checkbox) checkbox.click();
        const submitBtn = Array.from(document.querySelectorAll('[role="alertdialog"] button')).find(b => b.innerText.includes('同意'));
        return {
          checked: checkbox?.checked,
          submitEnabled: submitBtn ? !submitBtn.disabled : false
        };
      })()`);
      const pass = Boolean(r3.checked && r3.submitEnabled);
      results.push({ dim: dim.name, scenario: '3. 勾选同意复选框', pass, details: r3 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 3. 勾选复选框启用提交:`, r3);
    }

    // 6. Scenario 6: Switch to Privacy Policy tab
    {
      await page.eval(`(() => {
        const tabs = Array.from(document.querySelectorAll('[role="alertdialog"] button'));
        const privacyTab = tabs.find(b => b.innerText.includes('隐私政策'));
        if (privacyTab) privacyTab.click();
      })()`);
      await new Promise(r => setTimeout(r, 300));

      const r6 = await page.eval(`(() => {
        const tabs = Array.from(document.querySelectorAll('[role="alertdialog"] button'));
        const privacyTab = tabs.find(b => b.innerText.includes('隐私政策'));
        const article = document.querySelector('[role="alertdialog"] article');
        return {
          tabActive: Boolean(privacyTab && privacyTab.hasAttribute('data-active')),
          hasPrivacyIntro: article ? article.innerText.includes('我们重视您的隐私') : false
        };
      })()`);
      const pass = Boolean(r6.tabActive && r6.hasPrivacyIntro);
      results.push({ dim: dim.name, scenario: '6. 打开隐私政策标签', pass, details: r6 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 6. 打开隐私政策标签:`, r6);
    }

    // 4. Scenario 4: Click Agree
    {
      await page.eval(`(() => {
        const submitBtn = Array.from(document.querySelectorAll('[role="alertdialog"] button')).find(b => b.innerText.includes('同意'));
        if (submitBtn) submitBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 400));

      const r4 = await page.eval(`(() => {
        return {
          agreementAccepted: localStorage.getItem('cursor-client:agreements:v1')?.includes('"accepted":true'),
          modalClosed: !document.querySelector('[role="alertdialog"]')
        };
      })()`);
      const pass = Boolean(r4.agreementAccepted && r4.modalClosed);
      results.push({ dim: dim.name, scenario: '4. 点击同意', pass, details: r4 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 4. 点击同意进入主界面:`, r4);
    }

    // 7. Scenario 7: Open Announcement Modal
    {
      await page.eval(`document.querySelector('button[aria-label="查看今日公告"]')?.click()`);
      await new Promise(r => setTimeout(r, 350));

      const r7 = await page.eval(`(() => {
        const modal = document.querySelector('[role="dialog"]');
        const header = modal ? modal.querySelector('header')?.innerText : null;
        const closeBtn = modal ? Array.from(modal.querySelectorAll('button')).find(b => b.innerText.includes('我知道了')) : null;
        return {
          modalOpen: Boolean(modal),
          title: header?.trim(),
          hasCloseBtn: Boolean(closeBtn)
        };
      })()`);

      // Close announcement modal
      await page.eval(`(() => {
        const closeBtn = Array.from(document.querySelectorAll('[role="dialog"] button')).find(b => b.innerText.includes('我知道了'));
        if (closeBtn) closeBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 300));
      const pass = Boolean(r7.modalOpen && r7.hasCloseBtn);
      results.push({ dim: dim.name, scenario: '7. 打开公告弹窗', pass, details: r7 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 7. 打开并关闭今日公告弹窗:`, r7);
    }

    // 9. Scenario 9: Input invalid license code
    {
      await page.eval(`(() => {
        const input = document.querySelector('input[type="password"]');
        if (input) {
          const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set;
          setter.call(input, 'INVALID_KEY');
          input.dispatchEvent(new Event('input', { bubbles: true }));
          input.dispatchEvent(new Event('change', { bubbles: true }));
        }
        const actionBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('激活'));
        if (actionBtn) actionBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 700));

      const toast9 = await page.eval(`(() => {
        const msg = document.body.innerText.includes('激活码无效或已过期');
        return { errorToastShown: msg };
      })()`);
      const pass = Boolean(toast9.errorToastShown);
      results.push({ dim: dim.name, scenario: '9. 输入错误激活码', pass, details: toast9 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 9. 错误激活码提示:`, toast9);
    }

    // 10. Scenario 10: Activating
    {
      await setServerDelay(400);
      await page.eval(`(() => {
        const input = document.querySelector('input[type="password"]');
        if (input) {
          const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set;
          setter.call(input, 'CW-8888-9999-7777');
          input.dispatchEvent(new Event('input', { bubbles: true }));
          input.dispatchEvent(new Event('change', { bubbles: true }));
        }
        const actionBtn = document.querySelector('div[class*="activationRow"] button[class*="actionButton"]');
        if (actionBtn) actionBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 60));

      const r10 = await page.eval(`(() => {
        const actionBtn = document.querySelector('div[class*="activationRow"] button[class*="actionButton"]');
        const isActivatingText = actionBtn ? (actionBtn.innerText.includes('处理中') || actionBtn.innerText.includes('激活中')) : false;
        const isButtonDisabled = actionBtn ? actionBtn.disabled : false;
        return { isActivatingText, isButtonDisabled };
      })()`);
      await setServerDelay(0);
      const pass = Boolean(r10.isActivatingText && r10.isButtonDisabled);
      results.push({ dim: dim.name, scenario: '10. 激活中', pass, details: r10 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 10. 激活中过渡状态:`, r10);
    }

    // 11. Scenario 11: Activation success
    {
      await new Promise(r => setTimeout(r, 600));

      const r11 = await page.eval(`(() => {
        const badge = document.querySelector('header span[class*="statusBadge"]')?.innerText;
        const codeBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('CW-8') && b.innerText.includes('7777'));
        const unlinkBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('解绑'));
        return {
          badgeText: badge?.trim(),
          isActivated: badge?.includes('已激活'),
          codeMaskedVisible: Boolean(codeBtn),
          unlinkButtonVisible: Boolean(unlinkBtn)
        };
      })()`);

      // Close auto-announcement modal if it appeared upon first activation
      await page.eval(`(() => {
        const closeBtn = Array.from(document.querySelectorAll('[role="dialog"] button')).find(b => b.innerText.includes('我知道了'));
        if (closeBtn) closeBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 300));

      const pass = Boolean(r11.isActivated && r11.codeMaskedVisible && r11.unlinkButtonVisible);
      results.push({ dim: dim.name, scenario: '11. 激活成功', pass, details: r11 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 11. 激活成功状态与解绑按钮:`, r11);
    }

    // 8. Scenario 8: Open Unbind Modal
    {
      await page.eval(`(() => {
        const unlinkBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('解绑'));
        if (unlinkBtn) unlinkBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 350));

      const r8 = await page.eval(`(() => {
        const modal = document.querySelector('[role="alertdialog"], [role="dialog"]');
        const header = modal ? modal.querySelector('header')?.innerText : null;
        const alertBox = modal ? modal.querySelector('div[class*="unbindAlert"]') : null;
        const cancelBtn = modal ? Array.from(modal.querySelectorAll('button')).find(b => b.innerText.includes('取消')) : null;
        return {
          modalOpen: Boolean(modal),
          title: header?.trim(),
          alertVisible: Boolean(alertBox && alertBox.offsetWidth > 0),
          cancelFound: Boolean(cancelBtn)
        };
      })()`);

      // Cancel unbind
      await page.eval(`(() => {
        const cancelBtn = Array.from(document.querySelectorAll('[role="alertdialog"] button, [role="dialog"] button')).find(b => b.innerText.includes('取消'));
        if (cancelBtn) cancelBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 300));
      const pass = Boolean(r8.modalOpen && r8.alertVisible && r8.cancelFound);
      results.push({ dim: dim.name, scenario: '8. 打开解绑弹窗', pass, details: r8 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 8. 打开解绑弹窗与黄色警告框:`, r8);
    }

    // 12. Scenario 12: Syncing
    {
      await setServerDelay(350);
      await page.eval(`document.querySelector('button[aria-label="同步授权和统计"]')?.click()`);
      await new Promise(r => setTimeout(r, 50));

      const r12Syncing = await page.eval(`(() => {
        const syncBtn = document.querySelector('button[aria-label="同步授权和统计"]');
        const badge = document.querySelector('header span[class*="statusBadge"]');
        const isSyncing = badge?.innerText.includes('同步中') || syncBtn?.disabled;
        return { isSyncing };
      })()`);

      await setServerDelay(0);
      await new Promise(r => setTimeout(r, 450));

      const toast12 = await page.eval(`(() => {
        return { syncedToast: document.body.innerText.includes('授权状态已同步') };
      })()`);
      const pass = Boolean(r12Syncing.isSyncing && toast12.syncedToast);
      results.push({ dim: dim.name, scenario: '12. 同步中', pass, details: { ...r12Syncing, ...toast12 } });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 12. 授权状态同步:`, { ...r12Syncing, ...toast12 });
    }

    // 13. Scenario 13: Service starting
    {
      await setServerDelay(400);
      await page.eval(`(() => {
        const startBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('启动服务'));
        if (startBtn) startBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 60));

      const r13 = await page.eval(`(() => {
        const startBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('启动中') || b.innerText.includes('启动服务'));
        const startingText = startBtn?.innerText.includes('启动中');
        const isButtonDisabled = startBtn?.disabled;
        const iconSpinning = Boolean(startBtn?.querySelector('[class*="spinning"]'));
        return { startingText, isButtonDisabled, iconSpinning };
      })()`);
      await setServerDelay(0);
      const pass = Boolean(r13.startingText && r13.isButtonDisabled && r13.iconSpinning);
      results.push({ dim: dim.name, scenario: '13. 服务启动中', pass, details: r13 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 13. 服务启动中状态:`, r13);
    }

    // 14. Scenario 14: Service running
    {
      await new Promise(r => setTimeout(r, 550));

      const r14 = await page.eval(`(() => {
        const statusText = document.body.innerText.includes('运行中');
        const tagOn = Array.from(document.querySelectorAll('span')).some(s => s.innerText.trim() === '已开启');
        const startDisabled = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('启动服务'))?.disabled;
        const stopEnabled = !Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('停止服务'))?.disabled;
        return {
          serviceRunningText: statusText,
          tagOnVisible: tagOn,
          startDisabled,
          stopEnabled
        };
      })()`);
      const pass = Boolean(r14.serviceRunningText && r14.tagOnVisible && r14.stopEnabled && r14.startDisabled);
      results.push({ dim: dim.name, scenario: '14. 服务运行中', pass, details: r14 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 14. 服务运行中:`, r14);
    }

    // 15. Scenario 15: Service stopping
    {
      await setServerDelay(400);
      await page.eval(`(() => {
        const stopBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('停止服务'));
        if (stopBtn) stopBtn.click();
      })()`);
      await new Promise(r => setTimeout(r, 60));

      const r15Stopping = await page.eval(`(() => {
        const stopBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('停止中') || b.innerText.includes('停止服务'));
        const stoppingText = stopBtn?.innerText.includes('停止中');
        const isButtonDisabled = stopBtn?.disabled;
        return { stoppingText, isButtonDisabled };
      })()`);
      await setServerDelay(0);
      await new Promise(r => setTimeout(r, 550));

      const r15Stopped = await page.eval(`(() => {
        const statusStopped = document.body.innerText.includes('未启动');
        const tagOff = Array.from(document.querySelectorAll('span')).some(s => s.innerText.trim() === '未开启');
        const startEnabled = !Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('启动服务'))?.disabled;
        return { statusStopped, tagOff, startEnabled };
      })()`);

      const pass = Boolean(r15Stopping.stoppingText && r15Stopping.isButtonDisabled && r15Stopped.statusStopped && r15Stopped.startEnabled);
      results.push({ dim: dim.name, scenario: '15. 服务停止中', pass, details: { ...r15Stopping, ...r15Stopped } });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 15. 服务停止中与恢复就绪:`, { ...r15Stopping, ...r15Stopped });
    }

    // 16. Scenario 16: Quota exceeded
    {
      mockState.license.status = 'quota_exceeded';
      mockState.license.data.used_amount = 100;
      mockState.license.data.total_amount = 100;
      mockState.license.data.remaining_amount = 0;
      mockState.license.data.usage_percent = 100;

      await page.eval(`document.querySelector('button[aria-label="同步授权和统计"]')?.click()`);
      await new Promise(r => setTimeout(r, 600));

      const r16 = await page.eval(`(() => {
        const badge = document.querySelector('header span[class*="statusBadge"]')?.innerText;
        const progressDanger = Boolean(document.querySelector('i[class*="progressDanger"]'));
        const quotaText = document.body.innerText.includes('额度已用完');
        const startBtnDisabled = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('启动服务'))?.disabled;
        return {
          badgeText: badge?.trim(),
          isQuotaExceeded: badge?.includes('额度已用完'),
          hasProgressDanger: progressDanger,
          quotaDescriptionShown: quotaText,
          startDisabled: startBtnDisabled
        };
      })()`);
      const pass = Boolean(r16.isQuotaExceeded && r16.hasProgressDanger && r16.startDisabled);
      results.push({ dim: dim.name, scenario: '16. 额度不足', pass, details: r16 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 16. 额度不足状态与服务禁用:`, r16);
    }

    // 17. Scenario 17: No models
    {
      mockState.models = [];
      mockState.cursorHarness.configured_models = 0;
      mockState.license.data.model_groups = [];

      await page.eval(`document.querySelector('button[aria-label="同步授权和统计"]')?.click()`);
      await new Promise(r => setTimeout(r, 600));

      const r17 = await page.eval(`(() => {
        const noModelText = document.body.innerText.includes('模型未加载');
        const configBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('去配置') || b.getAttribute('aria-label') === '去配置' || b.getAttribute('title') === '去配置');
        return {
          noModelText,
          configButtonVisible: Boolean(configBtn && configBtn.offsetWidth > 0)
        };
      })()`);
      const pass = Boolean(r17.noModelText && r17.configButtonVisible);
      results.push({ dim: dim.name, scenario: '17. 没有模型', pass, details: r17 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 17. 没有模型显示快捷配置:`, r17);
    }

    // 18. Scenario 18: Models loaded but service stopped
    {
      mockState.license.status = 'active';
      mockState.license.activated = true;
      mockState.license.license_code_masked = 'CW-8888-9999-7777';
      mockState.models = [
        { model_hash: 'm1', sort_order: 1, display_name: 'Claude Sonnet 4', type: 'anthropic', base_url: 'https://api.anthropic.com', model_id: 'claude-3-7-sonnet' }
      ];
      mockState.cursorHarness.configured_models = 1;
      mockState.license.data.model_groups = [{ group_name: '默认分组', model_count: 1 }];
      mockState.cursorHarness.settings_applied = false;

      await page.eval(`document.querySelector('button[aria-label="同步授权和统计"]')?.click()`);
      await new Promise(r => setTimeout(r, 600));

      const r18 = await page.eval(`(() => {
        const modelLoaded = document.body.innerText.includes('模型已加载');
        const startBtn = Array.from(document.querySelectorAll('button')).find(b => b.innerText.includes('启动服务'));
        return {
          modelLoaded,
          startEnabled: startBtn ? !startBtn.disabled : false
        };
      })()`);
      const pass = Boolean(r18.modelLoaded && r18.startEnabled);
      results.push({ dim: dim.name, scenario: '18. 有模型但服务未启动', pass, details: r18 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 18. 有模型服务就绪:`, r18);
    }

    // 5. Scenario 5: Click Reject in fresh session
    {
      await page.eval(`
        localStorage.clear();
        location.reload();
      `);
      await new Promise(r => setTimeout(r, 1000));

      const r5 = await page.eval(`(() => {
        let closed = false;
        window.close = () => { closed = true; };
        const rejectBtn = Array.from(document.querySelectorAll('[role="alertdialog"] button')).find(b => b.innerText.includes('拒绝'));
        if (rejectBtn) rejectBtn.click();
        return { rejectClicked: Boolean(rejectBtn), closedInvoked: closed };
      })()`);
      const pass = Boolean(r5.rejectClicked && r5.closedInvoked);
      results.push({ dim: dim.name, scenario: '5. 点击拒绝', pass, details: r5 });
      console.log(`  [${pass ? 'PASS' : 'FAIL'}] 5. 点击拒绝关闭/退出调用:`, r5);
    }

    // Final layout and overflow check for this dimension
    const layoutCheck = await page.eval(`(() => {
      const scrollWidth = document.documentElement.scrollWidth;
      const clientWidth = document.documentElement.clientWidth;
      const horizontalOverflow = scrollWidth > clientWidth + 1;
      return { scrollWidth, clientWidth, horizontalOverflow };
    })()`);
    console.log(`  Layout check (${dim.name}): scrollWidth=${layoutCheck.scrollWidth}, clientWidth=${layoutCheck.clientWidth}, overflow=${layoutCheck.horizontalOverflow}`);
    results.push({ dim: dim.name, scenario: '页面整体无水平溢出', pass: !layoutCheck.horizontalOverflow, details: layoutCheck });
  }

  console.log(`\n======================================================`);
  console.log(`Console Errors Recorded: ${cdp.consoleErrors.length}`);
  if (cdp.consoleErrors.length > 0) {
    console.log(cdp.consoleErrors);
  }
  console.log(`======================================================`);

  const failed = results.filter(r => !r.pass);
  console.log(`\nTotal tests run: ${results.length}, Passed: ${results.length - failed.length}, Failed: ${failed.length}`);
  if (failed.length > 0) {
    console.error('Failed tests:', JSON.stringify(failed, null, 2));
  }

  chrome.kill();
  server.close();
  try { fs.rmSync(userDataDir, { recursive: true, force: true }); } catch {}

  process.exit(failed.length > 0 ? 1 : 0);
}

runTests().catch((err) => {
  console.error('Test execution failed:', err);
  process.exit(1);
});
