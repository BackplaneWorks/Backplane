"""Exercise the renderer pipe on an assembled scratch scene, without a display."""
from pathlib import Path
import subprocess
import sys
import threading


def frame(output, samples):
    denoised = False
    while True:
        line = output.readline(4096)
        if not line:
            raise RuntimeError("Renderer closed before sending a frame")
        if b"OIDN" in line and b"denoised" in line:
            denoised = True
        if not line.startswith(b"frame "):
            continue
        _, size, width, height, count, ortho, shot = line.split()
        if (int(width), int(height), int(count)) != (256, 192, samples):
            raise RuntimeError(f"Unexpected frame header {line!r}")
        if not 100 < int(size) < 2_000_000:
            raise RuntimeError(f"Invalid JPEG size {size!r}")
        jpeg = output.read(int(size))
        if len(jpeg) != int(size) or not jpeg.startswith(b"\xff\xd8") or not jpeg.endswith(b"\xff\xd9"):
            raise RuntimeError("Corrupt JPEG on binary stdout")
        if samples and not denoised:
            raise RuntimeError("No OIDN completion message for traced frame")
        return jpeg


def main(binary, scene):
    command = [binary, "--serve", "--scene", scene, "--width", "256", "--height", "192"]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as renderer:
        timeout = threading.Timer(180, renderer.kill)
        timeout.start()
        try:
            frame(renderer.stdout, 0)
            frame(renderer.stdout, 32)
            previous = None
            for action in ("set realtime 1", "roll 90", "exposure 1.5", "aperture 4", "set realtime 0"):
                renderer.stdin.write((action + "\n").encode())
                renderer.stdin.flush()
                current = frame(renderer.stdout, 0)
                if action in ("roll 90", "exposure 1.5") and previous == current:
                    raise RuntimeError(f"{action} did not change the preview")
                previous = current
            frame(renderer.stdout, 32)
            renderer.stdin.close()
            if renderer.wait(timeout=15):
                raise RuntimeError(f"Renderer exited with {renderer.returncode}")
        finally:
            timeout.cancel()
            if renderer.poll() is None:
                renderer.kill()
    print("Stream verified: roll, exposure, aperture response, two 32-sample OIDN frames")


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
