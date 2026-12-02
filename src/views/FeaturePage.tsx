import type { ReactNode } from "react";
import { useSecondaryNav } from "../hooks/useSecondaryNav";

interface FeaturePageProps {
  title: string;
  description?: string;
  navigationLabel: string;
  sections: { id: string; label: string }[];
  selected: number;
  onSelect: (index: number) => void;
  focusIndex: number;
  onFocus: (index: number) => void;
  actions?: ReactNode;
  children: ReactNode;
}

export function FeaturePage({
  title, description, navigationLabel, sections, selected, onSelect, focusIndex, onFocus, actions, children,
}: FeaturePageProps) {
  const select = (index: number) => {
    onSelect(index);
    onFocus(index);
  };
  useSecondaryNav(sections.length, selected, select);

  return (
    <section className="feature-page" aria-label={title}>
      <header className="feature-heading">
        <h2>{title}</h2>
        {description && <p>{description}</p>}
      </header>
      <div className="feature-toolbar">
        <nav className="feature-nav" aria-label={navigationLabel}>
          {sections.map(({ id, label }, index) => (
            <button
              key={id}
              type="button"
              aria-current={selected === index ? "true" : undefined}
              data-tv-idx={index}
              className={focusIndex === index ? "focused" : undefined}
              onMouseEnter={() => onFocus(index)}
              onFocus={() => onFocus(index)}
              onClick={() => select(index)}
            >
              {label}
            </button>
          ))}
        </nav>
        {actions && <div className="feature-actions">{actions}</div>}
      </div>
      <div className="feature-content">{children}</div>
    </section>
  );
}
