import { setActivePinia, createPinia } from 'pinia';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiAbortError, ApiError } from '@/api/client';
import { apiClient, type HistoryPoint } from '@/api';
import { makeNode } from '@/api/__fixtures__/nodes';
import { useNodeHistoryStore } from './nodeHistory';
import { useNodesStore } from './nodes';

vi.mock('@/api', async () => {
  const actual = await vi.importActual<typeof import('@/api')>('@/api');
  return {
    ...actual,
    apiClient: {
      ...actual.apiClient,
      listNodes: vi.fn(),
      nodeHistory: vi.fn(),
    },
  };
});

const mockListNodes = vi.mocked(apiClient.listNodes);
const mockNodeHistory = vi.mocked(apiClient.nodeHistory);

describe('useNodesStore', () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    mockListNodes.mockReset();
    mockNodeHistory.mockReset();
  });

  afterEach(() => {
    vi.clearAllMocks();
  });

  it('populates nodes on success', async () => {
    const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
    const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });
    mockListNodes.mockResolvedValueOnce([a, b]);
    const store = useNodesStore();

    await store.refresh();
    expect(store.nodes).toEqual([a, b]);
    expect(store.error).toBeNull();
  });

  it('captures non-abort errors', async () => {
    mockListNodes.mockRejectedValueOnce(new ApiError(503, 'down'));
    const store = useNodesStore();

    await store.refresh();
    expect(store.nodes).toEqual([]);
    expect(store.error).toBeInstanceOf(ApiError);
  });

  it('treats ApiAbortError as silent (redirect in flight)', async () => {
    mockListNodes.mockRejectedValueOnce(new ApiAbortError('redirect'));
    const store = useNodesStore();

    await store.refresh();
    expect(store.error).toBeNull();
  });

  it('skips concurrent refresh() calls', async () => {
    let resolve: (v: never[]) => void = () => {};
    mockListNodes.mockReturnValueOnce(
      new Promise((r) => {
        resolve = r;
      }),
    );
    const store = useNodesStore();

    const first = store.refresh();
    void store.refresh();
    expect(mockListNodes).toHaveBeenCalledTimes(1);

    resolve([]);
    await first;
    expect(mockListNodes).toHaveBeenCalledTimes(1);
  });

  describe('incremental updates (WS)', () => {
    it('applyServerState replaces the entire Map', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });

      store.applyServerState([a], '2026-06-01T12:00:00Z');
      expect(store.nodes).toEqual([a]);

      store.applyServerState([b], '2026-06-01T12:01:00Z');
      expect(store.nodes).toEqual([b]);
    });

    it('upsertNode merges into the Map', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });

      store.applyServerState([a], '2026-06-01T12:00:00Z');
      store.upsertNode(b, '2026-06-01T12:01:00Z');

      expect(store.nodes).toHaveLength(2);
      expect(store.nodes).toContainEqual(a);
      expect(store.nodes).toContainEqual(b);
    });

    it('updates an existing node without rebuilding the list or map', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });
      const updatedA = makeNode({
        identity: { node_id: 'a', node_label: 'A Updated', hostname: 'a', tags: [] },
      });
      store.applyServerState([a, b], '2026-06-01T12:00:00Z');
      const listReference = store.nodes;
      const mapReference = store.nodesById;

      store.upsertNode(updatedA, '2026-06-01T12:01:00Z');

      expect(store.nodes).toBe(listReference);
      expect(store.nodesById).toBe(mapReference);
      expect(store.nodes).toEqual([updatedA, b]);
      expect(store.nodesById.get('a')).toEqual(updatedA);
    });

    it('removeNode deletes from the Map', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });

      store.applyServerState([a, b], '2026-06-01T12:00:00Z');
      store.removeNode('a', '2026-06-01T12:01:00Z');

      expect(store.nodes).toEqual([b]);
    });

    it('removes the deleted node history while preserving other node caches', async () => {
      mockNodeHistory.mockResolvedValue([]);
      const store = useNodesStore();
      const history = useNodeHistoryStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });
      store.applyServerState([a, b], '2026-06-01T12:00:00Z');
      await history.loadIfStale('a');
      await history.loadIfStale('b');
      const aEntry = history.entries['a'];
      const bEntry = history.entries['b'];
      store.upsertNode(
        makeNode({ identity: { node_id: 'a', node_label: 'Updated', hostname: 'a', tags: [] } }),
        '2026-06-01T12:00:30Z',
      );
      expect(history.entries['a']).toBe(aEntry);

      store.removeNode('a', '2026-06-01T12:01:00Z');

      expect(history.entries['a']).toBeUndefined();
      expect(history.entries['b']).toBe(bEntry);
    });

    it('clears histories omitted from an authoritative server state', async () => {
      mockNodeHistory.mockResolvedValue([]);
      const store = useNodesStore();
      const history = useNodeHistoryStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });
      store.applyServerState([a, b], '2026-06-01T12:00:00Z');
      await history.loadIfStale('a');
      await history.loadIfStale('b');
      const bEntry = history.entries['b'];

      store.applyServerState([b], '2026-06-01T12:01:00Z');

      expect(history.entries['a']).toBeUndefined();
      expect(history.entries['b']).toBe(bEntry);
    });

    it('does not restore a removed history entry when its request finishes', async () => {
      let resolveHistory: (points: HistoryPoint[]) => void = () => {};
      mockNodeHistory.mockReturnValueOnce(
        new Promise<HistoryPoint[]>((resolve) => {
          resolveHistory = resolve;
        }),
      );
      const store = useNodesStore();
      const history = useNodeHistoryStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      store.applyServerState([a], '2026-06-01T12:00:00Z');
      const request = history.loadIfStale('a');
      const removedEntry = history.entries['a'];

      store.removeNode('a', '2026-06-01T12:01:00Z');
      resolveHistory([
        {
          node_id: 'a',
          recorded_at: '2026-06-01T12:00:00Z',
          cpu_usage_percent: 10,
          load_one: 0.5,
          load_five: null,
          load_fifteen: null,
          memory_used_percent: 25,
          rx_bytes_per_sec: null,
          tx_bytes_per_sec: null,
          latency_ms: null,
          packet_loss_percent: null,
          disk_used_percent: null,
        },
      ]);
      await request;

      expect(removedEntry?.points).toHaveLength(1);
      expect(history.entries['a']).toBeUndefined();
    });

    it('reindexes nodes after removal for later in-place updates', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });
      const c = makeNode({ identity: { node_id: 'c', node_label: 'C', hostname: 'c', tags: [] } });
      const updatedC = makeNode({
        identity: { node_id: 'c', node_label: 'C Updated', hostname: 'c', tags: [] },
      });
      store.applyServerState([a, b, c], '2026-06-01T12:00:00Z');

      store.removeNode('a', '2026-06-01T12:01:00Z');
      store.upsertNode(updatedC, '2026-06-01T12:02:00Z');

      expect(store.nodes).toEqual([b, updatedC]);
      expect(store.nodesById.get('c')).toEqual(updatedC);
    });

    it('applyServerState always accepts (no guard)', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });

      store.applyServerState([a], '2026-06-01T12:01:00Z');
      // Even with older timestamp, InitialState is always accepted
      store.applyServerState([b], '2026-06-01T12:00:00Z');

      expect(store.nodes).toEqual([b]);
      expect(store.lastGeneratedAt).toBe('2026-06-01T12:00:00Z');
    });

    it('rejects stale upsertNode', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const aUpdated = makeNode({
        identity: { node_id: 'a', node_label: 'A Updated', hostname: 'a', tags: [] },
      });

      store.applyServerState([a], '2026-06-01T12:01:00Z');
      store.upsertNode(aUpdated, '2026-06-01T12:00:00Z');

      expect(store.nodes[0]?.identity.node_label).toBe('A');
    });

    it('rejects stale removeNode', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });

      store.applyServerState([a], '2026-06-01T12:01:00Z');
      const removed = store.removeNode('a', '2026-06-01T12:00:00Z');

      expect(store.nodes).toEqual([a]);
      expect(removed).toBe(false);
    });

    it('InitialState resets timestamp guard (Lagged resync)', () => {
      const store = useNodesStore();
      const a = makeNode({ identity: { node_id: 'a', node_label: 'A', hostname: 'a', tags: [] } });
      const b = makeNode({ identity: { node_id: 'b', node_label: 'B', hostname: 'b', tags: [] } });
      const c = makeNode({ identity: { node_id: 'c', node_label: 'C', hostname: 'c', tags: [] } });

      // Initial state at T1
      store.applyServerState([a], '2026-06-01T12:01:00Z');
      expect(store.lastGeneratedAt).toBe('2026-06-01T12:01:00Z');

      // Incremental update at T2
      store.upsertNode(b, '2026-06-01T12:02:00Z');
      expect(store.nodes).toHaveLength(2);
      expect(store.lastGeneratedAt).toBe('2026-06-01T12:02:00Z');

      // Server detects Lagged, re-sends InitialState with same timestamp T2
      // (idempotent resend — strict < allows this)
      store.applyServerState([a, b, c], '2026-06-01T12:02:00Z');
      expect(store.nodes).toHaveLength(3);
      expect(store.nodes).toContainEqual(a);
      expect(store.nodes).toContainEqual(b);
      expect(store.nodes).toContainEqual(c);

      // Subsequent incremental at T3 still works
      const d = makeNode({ identity: { node_id: 'd', node_label: 'D', hostname: 'd', tags: [] } });
      store.upsertNode(d, '2026-06-01T12:03:00Z');
      expect(store.nodes).toHaveLength(4);
    });
  });
});
