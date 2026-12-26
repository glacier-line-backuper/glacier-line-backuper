import React from 'react';
import ReactDOM from 'react-dom/client';
import { IS_DEMO, loadDemo } from './api';
import { App } from './App';
import './styles.css';

function start() {
  ReactDOM.createRoot(document.getElementById('root')!).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>
  );
}

if (IS_DEMO) {
  void loadDemo().then(start);
} else {
  start();
}
