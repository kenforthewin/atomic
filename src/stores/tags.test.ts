import { describe, it, expect, beforeEach, vi } from 'vitest';
import { useTagsStore, type TagWikiPrompts, type TagWithCount } from './tags';
import { useUIStore } from './ui';

const invoke = vi.fn();
vi.mock('../lib/transport', () => ({
  getTransport: () => ({ invoke, subscribe: () => () => {} }),
}));

/// The per-tag wiki prompt actions. They are deliberately cache-free: the
/// prompts never ride the tag tree, so a stale copy in the store would be a
/// liability rather than a speed-up.

const TAG = 'tag-1';

function prompts(generation: string | null, update: string | null): TagWikiPrompts {
  return { generation_prompt: generation, update_prompt: update };
}

describe('tag wiki prompts', () => {
  beforeEach(() => {
    invoke.mockReset();
    useTagsStore.getState().reset();
  });

  it('reads a tag\'s prompts on demand', async () => {
    invoke.mockResolvedValue(prompts('write a checklist', null));

    const result = await useTagsStore.getState().fetchTagWikiPrompts(TAG);

    expect(invoke).toHaveBeenCalledWith('get_tag_wiki_prompts', { id: TAG });
    expect(result).toEqual(prompts('write a checklist', null));
    // Nothing about the tree changed, so nothing was refetched.
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it('saves both prompts and returns what the server stored', async () => {
    // Blank fields clear the override; the server answers with the
    // normalized record, which is what callers should render.
    invoke.mockResolvedValue(prompts('write a checklist', null));

    const result = await useTagsStore
      .getState()
      .saveTagWikiPrompts(TAG, prompts('write a checklist', '   '));

    expect(invoke).toHaveBeenCalledWith('set_tag_wiki_prompts', {
      id: TAG,
      generation_prompt: 'write a checklist',
      update_prompt: '   ',
    });
    expect(result).toEqual(prompts('write a checklist', null));
  });

  it('writes the tag the caller named, not one riding on the payload', async () => {
    // The prompts object is caller data; a stray `id` on it must not be able
    // to redirect the write onto a different tag.
    invoke.mockResolvedValue(prompts('write a checklist', null));

    await useTagsStore
      .getState()
      .saveTagWikiPrompts(TAG, { ...prompts('write a checklist', null), id: 'other-tag' } as TagWikiPrompts);

    expect(invoke).toHaveBeenCalledWith('set_tag_wiki_prompts', {
      id: TAG,
      generation_prompt: 'write a checklist',
      update_prompt: null,
    });
  });

  it('surfaces failures to the caller and to the store', async () => {
    invoke.mockRejectedValue(new Error('tag not found'));

    await expect(useTagsStore.getState().fetchTagWikiPrompts(TAG)).rejects.toThrow('tag not found');
    expect(useTagsStore.getState().error).toContain('tag not found');

    await expect(
      useTagsStore.getState().saveTagWikiPrompts(TAG, prompts('x', null)),
    ).rejects.toThrow('tag not found');
    expect(useTagsStore.getState().error).toContain('tag not found');
  });

  it('rejects with whatever the transport threw, including a bare string', async () => {
    // The HTTP transport throws the raw error body rather than an Error, and
    // an error response with no body throws `''`. UI that renders the message
    // has to supply its own fallback text — see TagWikiPromptModal.
    invoke.mockRejectedValue('');

    await expect(useTagsStore.getState().fetchTagWikiPrompts(TAG)).rejects.toBe('');
    expect(useTagsStore.getState().error).toBe('');
  });
});

/// The server's tree is pruned: leaf tags with fewer than two atoms are left
/// out, and a parent's full child list is fetched when it is expanded. Every
/// refetch has to put those children back for the parents that are expanded.
describe('tag tree refetch', () => {
  function tag(id: string, patch: Partial<TagWithCount> = {}): TagWithCount {
    return {
      id,
      name: id,
      parent_id: null,
      created_at: '2026-01-01T00:00:00Z',
      atom_count: 0,
      children_total: 0,
      children: [],
      ...patch,
    } as TagWithCount;
  }

  /** What the server holds: the pruned tree, and each parent's full children. */
  function serve(pruned: TagWithCount[], fullChildren: Record<string, TagWithCount[]>) {
    invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command === 'get_all_tags') return pruned;
      if (command === 'get_tag_children') {
        const all = fullChildren[args!.parentId as string];
        if (!all) throw new Error('unexpected children fetch');
        const offset = args!.offset as number;
        return { children: all.slice(offset, offset + (args!.limit as number)), total: all.length };
      }
      return undefined;
    });
  }

  const childFetches = () =>
    invoke.mock.calls.filter(([command]) => command === 'get_tag_children').map(([, args]) => args);

  beforeEach(() => {
    invoke.mockReset();
    useTagsStore.getState().reset();
    useUIStore.setState({ expandedTagIds: {} });
  });

  it('keeps an expanded parent\'s low-count children across a mutation', async () => {
    // "topics" has three children; only "big" survives the server's pruning.
    const full = [tag('big', { atom_count: 5 }), tag('small', { atom_count: 1 }), tag('new')];
    serve([tag('topics', { children_total: 3, children: [full[0]] })], { topics: full });
    useUIStore.setState({ expandedTagIds: { topics: true } });

    await useTagsStore.getState().deleteTag('elsewhere');

    // Regression: the refetch used to install the pruned tree as-is, leaving
    // the parent marked expanded with its children gone.
    const [topics] = useTagsStore.getState().tags;
    expect(topics.children.map((c) => c.id)).toEqual(['big', 'small', 'new']);
    expect(topics.children_total).toBe(3);
  });

  it('leaves collapsed parents pruned', async () => {
    serve([tag('topics', { children_total: 3, children: [tag('big', { atom_count: 5 })] })], {});

    await useTagsStore.getState().fetchTags();

    expect(childFetches()).toEqual([]);
    expect(useTagsStore.getState().tags[0].children.map((c) => c.id)).toEqual(['big']);
  });

  it('does not refetch a parent the pruned tree already shows in full', async () => {
    const children = [tag('a', { atom_count: 3 }), tag('b', { atom_count: 2 })];
    serve([tag('topics', { children_total: 2, children })], {});
    useUIStore.setState({ expandedTagIds: { topics: true } });

    await useTagsStore.getState().fetchTags();

    expect(childFetches()).toEqual([]);
  });

  it('restores an expanded parent nested under another', async () => {
    // The children endpoint returns one level, so "ai" arrives without its own
    // children and has to be restored in turn.
    const ai = tag('ai', { atom_count: 4, children_total: 1 });
    serve([tag('topics', { children_total: 2, children: [ai] })], {
      topics: [ai, tag('misc')],
      ai: [tag('agents', { atom_count: 1 })],
    });
    useUIStore.setState({ expandedTagIds: { topics: true, ai: true } });

    await useTagsStore.getState().fetchTags();

    const [topics] = useTagsStore.getState().tags;
    expect(topics.children.map((c) => c.id)).toEqual(['ai', 'misc']);
    expect(topics.children[0].children.map((c) => c.id)).toEqual(['agents']);
  });

  it('reloads as many children as were showing', async () => {
    const full = Array.from({ length: 250 }, (_, i) => tag(`t${i}`));
    serve([tag('topics', { children_total: 250 })], { topics: full });
    useUIStore.setState({ expandedTagIds: { topics: true } });
    const store = useTagsStore.getState();

    // First load shows a page; the user pages once more, then a refetch lands.
    await store.fetchTags();
    await store.fetchMoreTagChildren('topics');
    expect(useTagsStore.getState().tags[0].children).toHaveLength(200);
    await store.fetchTags();

    expect(useTagsStore.getState().tags[0].children).toHaveLength(200);
    const fetches = childFetches();
    expect(fetches[fetches.length - 1]).toMatchObject({ offset: 0, limit: 200 });
  });

  it('falls back to the pruned children when a child fetch fails', async () => {
    serve([tag('topics', { children_total: 3, children: [tag('big', { atom_count: 5 })] })], {});
    useUIStore.setState({ expandedTagIds: { topics: true } });

    await useTagsStore.getState().fetchTags();

    const state = useTagsStore.getState();
    expect(state.error).toBeNull();
    expect(state.tags[0].children.map((c) => c.id)).toEqual(['big']);
  });
});
