#!/usr/bin/env python3
"""Keeps the whole Mac's CPU use within a target band while a command runs, adding only what other work leaves out.

Usage: load_band.py --low 85 --high 95 [--log FILE] -- <command...>

stress.sh runs each stress run in it. One worker per core spins for a share of each 50 ms period (its duty); every second the controller reads the machine's
CPU use (`top`, the same figure Activity Monitor shows) and moves the shared duty toward the band's middle: up when
the machine is below the band (other work ended), down when above (other work started). It never goes below zero, so
outside work above the band is reported, not compensated. The workers run at normal priority, as the other agents'
builds do. The command starts once a reading is in the band (at most 30 s later). The command's exit status is this
script's; the workers end with it (they are this script's own children).
Each second's reading while the command runs is appended to --log as "<time> <busy %> <duty>", for the tally to show
what the run saw.
"""
import argparse
import multiprocessing
import os
import re
import subprocess
import sys
import threading
import time

PERIOD = 0.05
SETTLE_LIMIT = 30


def worker(duty, stop):
    while not stop.is_set():
        start = time.perf_counter()
        busy = PERIOD * duty.value
        while time.perf_counter() - start < busy:
            pass
        rest = PERIOD - (time.perf_counter() - start)
        if rest > 0:
            time.sleep(rest)


def machine_busy():
    """The machine's CPU use in percent over the last second, all cores together (100 = every core busy)."""
    out = subprocess.run(['top', '-l', '2', '-s', '1', '-n', '0'], capture_output=True, text=True, check=True).stdout
    idle = re.findall(r'CPU usage:.*?([\d.]+)% idle', out)
    return 100.0 - float(idle[-1])


def control(duty, stop, low, high, log, settled, running):
    target = (low + high) / 2
    while not stop.is_set():
        busy = machine_busy()
        if low <= busy <= high:
            settled.set()
        if busy < low or busy > high:
            duty.value = min(1.0, max(0.0, duty.value + (target - busy) / 100.0))
        if log and running.is_set():
            with open(log, 'a') as file:
                file.write(f'{time.strftime("%H:%M:%S")} {busy:.0f} {duty.value:.2f}\n')


def main():
    parser = argparse.ArgumentParser(description='Run a command with the Mac kept within a CPU-use band.')
    parser.add_argument('--low', type=float, required=True, help='lower bound, percent of all cores')
    parser.add_argument('--high', type=float, required=True, help='upper bound, percent of all cores')
    parser.add_argument('--log', help='append each second\'s reading here')
    parser.add_argument('command', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ['--'] else args.command
    if not command or not 0 <= args.low < args.high <= 100:
        parser.error('needs 0 <= --low < --high <= 100 and a command after --')

    duty = multiprocessing.Value('d', 0.0, lock=False)
    stop = multiprocessing.Event()
    workers = [multiprocessing.Process(target=worker, args=(duty, stop), daemon=True) for _ in range(os.cpu_count())]
    for process in workers:
        process.start()
    settled = threading.Event()
    running = threading.Event()
    controller = threading.Thread(target=control, args=(duty, stop, args.low, args.high, args.log, settled, running),
                                  daemon=True)
    controller.start()
    # The command starts once the machine is in the band (or after SETTLE_LIMIT s, if outside work keeps it above).
    settled.wait(SETTLE_LIMIT)
    running.set()
    try:
        return subprocess.run(command).returncode
    finally:
        stop.set()
        for process in workers:
            process.join(timeout=2)


if __name__ == '__main__':
    sys.exit(main())
