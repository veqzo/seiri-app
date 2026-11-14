import { Component, Fragment, type ErrorInfo, type ReactNode } from "react";
import { CircleX } from "lucide-react";
import { Button } from "@/components/ui/button";

interface State {
  failed: boolean;
  generation: number;
}

/**
 * Catches render errors so that a bug in one view never leaves a blank or
 * black window. "Reload view" remounts the children with fresh state.
 */
export class ErrorBoundary extends Component<{ children: ReactNode }, State> {
  state: State = { failed: false, generation: 0 };

  static getDerivedStateFromError(): Partial<State> {
    return { failed: true };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Render error", error, info.componentStack);
  }

  render() {
    if (!this.state.failed)
      return <Fragment key={this.state.generation}>{this.props.children}</Fragment>;
    return (
      <div className="error-boundary" role="alert">
        <CircleX aria-hidden="true" />
        <h1>Something went wrong in this view</h1>
        <p>
          Seiri could not show this view. Your files were not changed. Reload
          the view to continue.
        </p>
        <Button
          onClick={() =>
            this.setState((state) => ({
              failed: false,
              generation: state.generation + 1,
            }))
          }
        >
          Reload view
        </Button>
      </div>
    );
  }
}
