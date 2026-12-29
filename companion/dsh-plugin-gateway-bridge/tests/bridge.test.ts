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

test('bridge enforces read-only scenes even under allow_scoped_write and permits writes in refactor scene', () => {
  const askBridge = createGatewayBridge({
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
  });
  const tutorBridge = createGatewayBridge({
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'tutor',
    classification: 'internal_L2',
  });
  const reviewBridge = createGatewayBridge({
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'review',
    classification: 'internal_L2',
  });
  const refactorBridge = createGatewayBridge({
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'refactor',
    classification: 'internal_L2',
  });

  assert.equal(askBridge.evaluateToolGuard('edit', 'lock_file_edit').allowed, false);
  assert.equal(askBridge.evaluateToolGuard('write', 'lock_file_edit').allowed, false);
  assert.equal(askBridge.evaluateToolGuard('apply_patch', 'lock_file_edit').allowed, false);
  assert.equal(askBridge.evaluateToolGuard('edit', 'allow_scoped_write').allowed, false);
  assert.equal(askBridge.evaluateToolGuard('EDIT', 'allow_scoped_write').allowed, false);
  assert.equal(askBridge.evaluateToolGuard('  Edit ', 'lock_file_edit').allowed, false);
  assert.equal(tutorBridge.evaluateToolGuard('write', 'allow_scoped_write').allowed, false);
  assert.equal(reviewBridge.evaluateToolGuard('apply_patch', 'allow_scoped_write').allowed, false);

  assert.equal(refactorBridge.evaluateToolGuard('edit', 'allow_scoped_write').allowed, true);
  assert.equal(refactorBridge.evaluateToolGuard('edit', 'lock_file_edit').allowed, false);
  assert.equal(refactorBridge.evaluateToolGuard('edit', 'suspend_thrashing').allowed, false);
});

test('bridge allows read-only fd-duplication while blocking file redirections and mutating shell commands', () => {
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
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'echo hi >> out.txt' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'echo hi 1> out.txt' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'git status 2> err.txt' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'git status &> all.txt' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'rm -rf ./tmp' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('BASH', 'allow_scoped_write', { command: 'git status 2> err.txt' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'git status' }).allowed,
    true,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'git status 2>&1' }).allowed,
    true,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'git status >&2' }).allowed,
    true,
  );
  assert.equal(
    bridge.evaluateToolGuard('bash', 'lock_file_edit', { command: 'git status 1>&2' }).allowed,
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
    bridge.evaluateToolGuard('pwsh', 'lock_file_edit', { command: 'Get-Content Cargo.toml 2> err.txt' }).allowed,
    false,
  );
  assert.equal(
    bridge.evaluateToolGuard('pwsh', 'lock_file_edit', { command: 'Get-Content Cargo.toml' }).allowed,
    true,
  );
  assert.equal(
    bridge.evaluateToolGuard('pwsh', 'lock_file_edit', { command: 'Get-Content Cargo.toml 2>&1' }).allowed,
    true,
  );
});

test('bridge injects optional M2 X-Card-Lease, X-Origin-Model, and X-Target-Shell headers and permits all lowered gw-compiler read-only commands in ask/tutor', () => {
  const bridge = createGatewayBridge({
    gatewayUrl: 'http://127.0.0.1:8787',
    scene: 'ask',
    classification: 'internal_L2',
    runId: 'wf_m2_bridge',
    cardLease: 'gw_lease_test_token_1234',
    originModel: 'qwen/qwen4-35b-a3b',
    targetShell: 'pwsh',
  });

  const headers = bridge.buildRequestHeaders({ lspErrors: 0, gitDirty: false });
  assert.equal(headers['X-Card-Lease'], 'gw_lease_test_token_1234');
  assert.equal(headers['X-Origin-Model'], 'qwen/qwen4-35b-a3b');
  assert.equal(headers['X-Target-Shell'], 'pwsh');

  // Every read-only command emitted by gw-compiler Tool Lowering must pass ask/tutor shell-classifier
  const bashLowered = [
    "rg -n --fixed-strings --max-count 50 --glob '*.rs' -- 'foo' '.'",
    "cargo test --package 'gw-proxy' 'foo'",
    "cargo check --package 'gw-proxy'",
    "npm test -- 'foo'",
    "pnpm test -- 'foo'",
    "pytest -k 'foo'",
    "git status --short -- 'src/lib.rs' | head -n 120",
    "git diff -- 'src/lib.rs' | head -n 120",
    "git diff --stat | head -n 120",
    "git log --oneline -n 120 -- 'src'",
    "curl -fsS 'http://127.0.0.1:8787/api/blobs/blob_12345678?start_line=1&end_line=200'",
  ];

  for (const scene of ['ask', 'tutor'] as const) {
    bridge.setScene(scene);
    for (const command of bashLowered) {
      assert.equal(
        bridge.evaluateToolGuard('bash', 'lock_file_edit', { command }).allowed,
        true,
        `expected lowered bash command to pass in ${scene}: ${command}`,
      );
    }
  }

  const pwshLowered = [
    "rg -n --fixed-strings --max-count 50 --glob '*.rs' -- 'foo' '.'",
    "cargo test --package 'gw-proxy' 'foo'",
    "cargo check --package 'gw-proxy'",
    "npm test '--' 'foo'",
    "pnpm test '--' 'foo'",
    "pytest -k 'foo'",
    "git status --short -- 'src/lib.rs' | Select-Object -First 120",
    "git diff -- 'src/lib.rs' | Select-Object -First 120",
    "git diff --stat | Select-Object -First 120",
    "git log --oneline -n 120 -- 'src'",
    "Invoke-RestMethod -Uri 'http://127.0.0.1:8787/api/blobs/blob_12345678?start_line=1&end_line=200'",
  ];

  for (const scene of ['ask', 'tutor'] as const) {
    bridge.setScene(scene);
    for (const command of pwshLowered) {
      assert.equal(
        bridge.evaluateToolGuard('pwsh', 'lock_file_edit', { command }).allowed,
        true,
        `expected lowered pwsh command to pass in ${scene}: ${command}`,
      );
    }
  }
});
