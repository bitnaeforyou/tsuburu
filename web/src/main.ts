import { mount } from 'svelte'
import App from './App.svelte'
import './app.css'
import { followTheSystemBars } from './lib/insets'
import { hydrate } from './lib/traces'

followTheSystemBars()

// The search box and the lists it puts back read the server's copy of what
// was looked for, so it is read before the first screen is drawn.
void hydrate().then(() => mount(App, { target: document.getElementById('app')! }))
