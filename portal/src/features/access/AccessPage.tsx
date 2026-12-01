import { useId, useState } from 'react';

interface Props {
  rejected: boolean;
  onToken: (token: string) => void;
}

/** An instance in Entra mode asks for a token. The portal does not sign in by itself. */
export function AccessPage({ rejected, onToken }: Props) {
  const [value, setValue] = useState('');
  const id = useId();
  const token = value.trim();
  return (
    <main className="gate">
      <h1>Fabric developer portal</h1>
      <p>This platform requires an access token.</p>
      {rejected ? (
        <p role="alert" className="notice danger">The platform rejected the token. It may have expired.</p>
      ) : null}
      <form
        onSubmit={(event) => {
          event.preventDefault();
          setValue('');
          onToken(token);
        }}
      >
        <label htmlFor={id}>Access token</label>
        <input
          id={id}
          type="password"
          autoComplete="off"
          spellCheck={false}
          value={value}
          onChange={(event) => setValue(event.target.value)}
          aria-describedby={`${id}-help`}
        />
        <p id={`${id}-help`} className="hint">
          The token stays in this tab&apos;s memory and is lost when you reload the page.
        </p>
        <button type="submit" className="primary" disabled={token === ''}>Continue</button>
      </form>
    </main>
  );
}
