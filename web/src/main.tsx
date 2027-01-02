import React from 'react';
import ReactDOM from 'react-dom/client';
import { IS_DEMO, loadDemo } from './api';
import { App } from './App';
import { demoPhone } from './lib/phone';
import './styles.css';

function start() {
  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>
  );
}

if (IS_DEMO) {
  if (new URLSearchParams(location.search).has('phone')) window.GlbPhone = demoPhone();
  void loadDemo().then(start);
} else {
  start();
}
