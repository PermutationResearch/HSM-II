# Active users get logged out while the cache is full of dead sessions

Under load our users get logged out at random even though they are active. The session
cache holds 1000 entries and most of them are long expired, but it still throws out live
sessions to make room. Reading a session also does not seem to protect it from being thrown out.
