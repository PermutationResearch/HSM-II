import sys
from datetime import date

from .schedule import charge_dates

for day in charge_dates(date.fromisoformat(sys.argv[1]), int(sys.argv[2])):
    print(day)
