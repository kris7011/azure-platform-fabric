import { Component, type ReactNode } from 'react';
import { ErrorNotice } from './states';

interface Props {
  /** A change ends the failed state, so leaving a failed page recovers without a reload. */
  resetKey: string;
  children: ReactNode;
}

/** Contains the failure of one page. Without it React removes the whole application. */
export class ErrorBoundary extends Component<Props, { failed: boolean }> {
  override state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  override componentDidUpdate(previous: Props) {
    if (this.state.failed && previous.resetKey !== this.props.resetKey) this.setState({ failed: false });
  }

  override render() {
    return this.state.failed ? <ErrorNotice error={undefined} /> : this.props.children;
  }
}
