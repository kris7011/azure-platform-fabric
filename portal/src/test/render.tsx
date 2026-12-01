import { render } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { Connection, Screens } from '../app/App';

/** Renders the whole application at one address, on top of the fake network. */
export function open(path: string) {
  const user = userEvent.setup();
  render(
    <MemoryRouter initialEntries={[path]}>
      <Connection>
        <Screens />
      </Connection>
    </MemoryRouter>,
  );
  return user;
}
