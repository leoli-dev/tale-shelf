import test from 'node:test';
import assert from 'node:assert/strict';
import { register } from 'node:module';
import React from 'react';
import { create, act } from 'react-test-renderer';

register('./tsx-hooks.mjs', import.meta.url);
const { QueueProvider, useQueue, useQueueActiveCount } = await import('../src/features/queue/QueueProvider.tsx');

globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const makeSnapshot = (active = []) => ({
  order_version: '1',
  paused: false,
  providers: [],
  active,
  recent: [],
  batch_history: [],
  batches: [],
});

test('QueueProvider preserves view references on unchanged polls and isolates active-count subscribers from poll churn', async () => {
  const pending = [];
  const api = {
    request: () => new Promise((resolve) => pending.push(resolve)),
  };
  let countRenders = 0;
  let queueRenders = 0;
  let latestQueue;
  let latestCount;

  function CountConsumer() {
    countRenders++;
    latestCount = useQueueActiveCount();
    return null;
  }
  function QueueConsumer() {
    queueRenders++;
    latestQueue = useQueue();
    return null;
  }

  let tree;
  await act(async () => {
    tree = create(
      React.createElement(
        QueueProvider,
        { api },
        React.createElement(CountConsumer),
        React.createElement(QueueConsumer),
      ),
    );
  });

  assert.equal(pending.length, 1);
  await act(async () => pending.shift()(makeSnapshot([])));
  const firstView = latestQueue.view;
  const firstVersion = latestQueue.readVersion;
  assert.equal(latestCount, 0);

  const countRendersAfterInitial = countRenders;
  const queueRendersAfterInitial = queueRenders;

  // Identical poll: view/readView keep reference equality, CountConsumer does not re-render, readVersion still advances.
  await act(async () => {
    void latestQueue.refresh();
  });
  await act(async () => pending.shift()(makeSnapshot([])));
  assert.equal(latestQueue.view, firstView);
  assert.equal(latestQueue.readView, firstView);
  assert.equal(latestQueue.readVersion, firstVersion + 1);
  assert.equal(countRenders, countRendersAfterInitial);
  assert.equal(queueRenders, queueRendersAfterInitial + 1);

  // Active count changes 0 -> 1: CountConsumer re-renders once.
  const job1 = { id: 'j1', status: 'running', chunks_done: 1, chunks_total: 4 };
  await act(async () => {
    void latestQueue.refresh();
  });
  await act(async () => pending.shift()(makeSnapshot([job1])));
  assert.equal(latestCount, 1);
  assert.equal(countRenders, countRendersAfterInitial + 1);

  // Active count stays 1 while chunks_done updates: view updates, CountConsumer does NOT re-render.
  const job2 = { id: 'j1', status: 'running', chunks_done: 2, chunks_total: 4 };
  await act(async () => {
    void latestQueue.refresh();
  });
  await act(async () => pending.shift()(makeSnapshot([job2])));
  assert.equal(latestQueue.view.active[0].chunks_done, 2);
  assert.equal(countRenders, countRendersAfterInitial + 1);

  await act(async () => tree.unmount());
});
