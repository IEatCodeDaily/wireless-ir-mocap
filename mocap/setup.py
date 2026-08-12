from setuptools import setup, find_packages

setup(
    name="irtracking",
    version="0.1.0",
    packages=find_packages(),
    python_requires=">=3.10,<3.11",
    install_requires=[
        "numpy",
        "opencv-python",
        "rerun-sdk==0.35.0",
    ],
)
