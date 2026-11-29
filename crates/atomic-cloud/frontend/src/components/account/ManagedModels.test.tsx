import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ManagedModels } from './ManagedModels';
import * as apiModule from '../../lib/api';
import { modelCatalogue } from '../../test/fixtures';

const catalogue = modelCatalogue().managed;

describe('ManagedModels', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  it('offers exactly the agentic models the server lists, in order', () => {
    render(<ManagedModels currentLlmModel="example/fast" catalogue={catalogue} onSaved={() => {}} />);

    const options = within(screen.getByLabelText(/agentic model/i)).getAllByRole('option');
    expect(options.map((o) => [o.getAttribute('value'), o.textContent])).toEqual(
      catalogue.agentic_models.map((m) => [m.id, m.label]),
    );
  });

  it('shows the pinned embedding and tagging models the server names', () => {
    render(<ManagedModels currentLlmModel="example/fast" catalogue={catalogue} onSaved={() => {}} />);

    expect(screen.getByText(catalogue.embedding_model)).toBeInTheDocument();
    expect(screen.getByText(catalogue.tagging_model)).toBeInTheDocument();
  });

  it('falls back to the first listed model when the config names none', () => {
    render(<ManagedModels currentLlmModel={null} catalogue={catalogue} onSaved={() => {}} />);

    expect(screen.getByLabelText(/agentic model/i)).toHaveValue(catalogue.agentic_models[0].id);
    expect(screen.getByRole('button', { name: /save model/i })).toBeDisabled();
  });

  it('saves only the chosen agentic model', async () => {
    const user = userEvent.setup();
    const result = { status: 'updated' } as unknown as apiModule.ProviderWriteResult;
    const spy = vi.spyOn(apiModule, 'updateModels').mockResolvedValue(result);
    const onSaved = vi.fn();
    render(<ManagedModels currentLlmModel="example/fast" catalogue={catalogue} onSaved={onSaved} />);

    await user.selectOptions(screen.getByLabelText(/agentic model/i), 'example/capable');
    await user.click(screen.getByRole('button', { name: /save model/i }));

    expect(spy).toHaveBeenCalledWith({ llm_model: 'example/capable' });
    expect(onSaved).toHaveBeenCalledWith(result);
  });
});
