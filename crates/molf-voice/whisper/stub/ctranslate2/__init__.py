"""A stand-in for CTranslate2 for the tests of transcribe.py: it sees a GPU,
which the stub of faster-whisper then fails to use."""


def get_cuda_device_count():
    return 1
