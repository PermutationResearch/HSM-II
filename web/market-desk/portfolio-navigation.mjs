const views = {
  choose: ['Choose your portfolio.', 'Choose an approach for your time horizon. You can adjust every holding.'],
  portfolio: ['Your portfolio.', 'Review your allocation, explore a market move, and save a version.'],
  saved: ['Saved portfolios.', 'Open a saved portfolio or bring in a model from a file.'],
};

export function portfolioNavigation(initialView) {
  const tabs = [...document.querySelectorAll('.portfolio-tabs [role="tab"]')];
  const fromHash = () => location.hash.slice(1);
  function show(view, { focus = false, history = true } = {}) {
    if (!Object.hasOwn(views, view)) view = initialView;
    for (const tab of tabs) {
      const selected = tab.dataset.view === view;
      tab.setAttribute('aria-selected', String(selected));
      tab.tabIndex = selected ? 0 : -1;
      document.getElementById(tab.getAttribute('aria-controls')).hidden = !selected;
      if (selected && focus) tab.focus();
    }
    document.getElementById('view-title').textContent = views[view][0];
    document.getElementById('view-description').textContent = views[view][1];
    if (history && fromHash() !== view) window.history.pushState(null, '', `#${view}`);
  }
  for (const tab of tabs) {
    tab.addEventListener('click', () => show(tab.dataset.view));
    tab.addEventListener('keydown', (event) => {
      const index = tabs.indexOf(tab);
      const next = { ArrowRight: (index + 1) % tabs.length, ArrowLeft: (index + tabs.length - 1) % tabs.length, Home: 0, End: tabs.length - 1 }[event.key];
      if (next === undefined) return;
      event.preventDefault();
      show(tabs[next].dataset.view, { focus: true });
    });
  }
  window.addEventListener('hashchange', () => show(fromHash(), { focus: true, history: false }));
  show(fromHash(), { history: false });
  return show;
}
