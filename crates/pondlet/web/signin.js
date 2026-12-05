// The sign-in page: served without a session (design 6.6). It takes the
// one-time key out of the address's fragment (never sent to a server), the
// address bar and the history, and trades it once (proto.js). Nothing else.
import { keyOf, signIn } from './proto.js';

const status = document.getElementById('status');
const detail = document.getElementById('detail');

function say(headline, more) {
  status.textContent = headline;
  detail.textContent = more;
  document.body.classList.add('signin-failed');
}

const key = keyOf(location.hash);
history.replaceState(null, '', location.pathname);

if (!key) {
  say(
    'This address has no sign-in key.',
    'Run `pondlet page` in a terminal on this machine: it prints an address that signs this browser in once.',
  );
} else {
  signIn(key).then((answer) => {
    if (answer === 200) location.replace('/');
    else if (answer) say('This sign-in address has been used, or has expired.', 'Each address works once, within a minute. Run `pondlet page` again for a new one.');
    else say('The daemon is not answering.', 'Run `pondlet page` in a terminal: it starts the daemon and prints a new address.');
  });
}
