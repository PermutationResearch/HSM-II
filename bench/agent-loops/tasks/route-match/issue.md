# "New user" page opens the profile page

`/users/new` shows the profile of a user called "new" because `/users/:id` is registered
first. Our plugins add routes in any order, so moving the line is not a fix. Someone also
said names with a space in them arrive as `Ana%20Lima`.
