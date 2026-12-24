# Security

zeta is an alpha. Faults are repaired in the newest version only, not in older ones.

Please report a security fault in private: on the page of the repository on GitHub choose **Security**, then **Report a
vulnerability**. Do not open a public issue for it. Say what `zeta --version` prints, your system, and how to see the
fault, best with a small script.

What counts, for example:

- another account of the computer can make your shell run its code: through startup files, function folders, the
  history, the cache, temporary files or the channel for signals between shells,
- a file, a file name or a history line runs a command only because it is read, completed or shown,
- a setuid shell, or one that gave up its rights, keeps rights it should not have.

Not a fault: a script or plugin that you start can do all that you can do. zeta has no restricted mode, and says so
when one is asked for.
