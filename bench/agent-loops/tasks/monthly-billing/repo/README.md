# billing

`charge_dates(signup, count, months=1)` lists the first `count` charges after sign-up, one
every `months` months. A charge falls on the sign-up day, or on the last day of months
that are too short. `next_charge(signup, today, months=1)` returns the first charge
strictly after `today`; it is never the sign-up day itself.
