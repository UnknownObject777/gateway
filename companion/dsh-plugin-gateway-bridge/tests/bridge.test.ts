import assert from 'node:assert/strict';
import test from 'node:test';

import { createGatewayBridge, name } from '../src/index.js';

test('bridge injects synchronous X-Workflow-* and X-Local-Diagnostics headers', () => {
  const bridge = createGatewayBridge({
    gatewayUrl: 'http://127.0.0.1:8787/',
    scene: 'ask',
    classification: 'internal_L2',
    runId: 'wf_test_001',
    worktreeId: 'wt_main',
  });

  assert.equal(name, 'gateway-bridge');
  assert.equal(bridge.gatewayUrl, 'http://127.0.0.1:8787');
  const headers = bridge.buildRequestHeaders({ lspErrors: 2, gitDirty: true });
  assert.deepEqual(headers, {
    'X-Workflow-Scene': 'ask',
    'X-Project-Classification': 'internal_L2',
    'X-Local-Diagnostics': 'lsp_errors=2;git_dirty=true',
    'X-Workflow-Run-Id': 'wf_test_001',
    'X-Worktree-Id': 'wt_main',
  });
});

test('bridge blocks mutating file tools under lock_file_edit policy', () => {
  const bridge = createGatewayBridge({
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  assert.equal(bridge.evaluateToolGuard('edit', 'lock_file_edit').allowed, false);
  assert.equal(bridge.evaluateToolGuard('write', 'lock_file_edit').allowed, false);
  assert.equal(bridge.evaluateToolGuard('apply_patch', 'lock_file_edit').allowed, false);
  assert.equal(bridge.evaluateToolGuard('edit', 'allow_scoped_write').allowed, true);
});

test('bridge blocks mutating bash and pwsh commands under lock_file_edit while allowing read-only inspection', () => {
  const bridge = createGatewayBridge({
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });

  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'echo hi > out.txt' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'rm -rf ./tmp' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'git status' }).allowed,
    true,
  );

  assert.equal(
    bridge.evaluateToolGuard('pwsh', 'lock_file_edit', { command: 'Set-Content -Path a.txt -Value x' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('pwsh', 'lock_file_edit', { command: 'Out-File -FilePath a.txt' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('pwsh', 'lock_file_edit', { command: 'Get-Content Cargo.toml' }).allowed,
    true,
  );
});
