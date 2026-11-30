import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { TagSelector } from './TagSelector';
import { useTagsStore, type TagWithCount } from '../../stores/tags';

const invoke = vi.fn();
vi.mock('../../lib/transport', () => ({
  getTransport: () => ({ invoke, subscribe: () => () => {} }),
}));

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

/// The sidebar's tree omits "Rust" (one atom, pruned by the server); the
/// unpruned tree has it. The picker must work from the latter.
const SIDEBAR_TREE = [tag('Topics', { children_total: 2, children: [tag('AI', { atom_count: 5 })] })];
const EVERY_TAG = [
  tag('Topics', {
    children_total: 2,
    children: [tag('AI', { atom_count: 5 }), tag('Rust', { atom_count: 1 })],
  }),
];

describe('TagSelector', () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    invoke.mockReset();
    useTagsStore.setState({ tags: SIDEBAR_TREE });
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  async function search(text: string) {
    await act(async () => {
      root.render(<TagSelector selectedTags={[]} onTagsChange={() => {}} />);
    });
    const input = container.querySelector('input')!;
    await act(async () => {
      // React tracks the value through the native setter, so assign with it.
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, text);
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
  }

  const optionLabels = () =>
    Array.from(container.querySelectorAll('button')).map((b) => b.textContent?.trim());

  it('finds a tag the sidebar tree leaves out', async () => {
    invoke.mockResolvedValue(EVERY_TAG);

    await search('rust');

    // Regression: the picker searched the pruned tree, so a low-count tag was
    // findable only after its parent had been expanded in the sidebar.
    expect(invoke).toHaveBeenCalledWith('get_all_tags', { minCount: 0 });
    expect(optionLabels()).toContain('Rust');
  });

  it('does not offer to create a tag that already exists out of sight', async () => {
    invoke.mockResolvedValue(EVERY_TAG);

    await search('Rust');

    expect(optionLabels().some((label) => label?.startsWith('Create'))).toBe(false);
  });

  it('withholds the create option until every tag is known', async () => {
    let resolve!: (tags: TagWithCount[]) => void;
    invoke.mockReturnValue(new Promise<TagWithCount[]>((r) => (resolve = r)));

    await search('Gardening');
    expect(optionLabels().some((label) => label?.startsWith('Create'))).toBe(false);

    await act(async () => resolve(EVERY_TAG));
    expect(optionLabels()).toContain('Create "Gardening"');
  });

  it('falls back to the sidebar tree when the full list cannot be loaded', async () => {
    invoke.mockRejectedValue(new Error('offline'));

    await search('ai');

    expect(optionLabels()).toContain('AI');
  });
});
