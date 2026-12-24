# A wrong password is tried again and again

We pass `shouldRetry: (e) => e.status >= 500`, but a 401 is still sent several times and the
account gets locked. Looking at the server log there is also one request more than the
`attempts` we ask for.
