# Infrared Indoor Localization

> **Warning**: This is an ongoing project. Many functionalities are still under development and may not be fully operational.

An indoor localization system initially design for drone swarm using infrared on a multi-camera setup. It uses the outside in approach to localize each objects within the detection area.

Embedded real-time design: [ESP32-S3 low-latency marker pipeline](docs/ESP32_S3_LOW_LATENCY_MARKER_PIPELINE.md)

Consolidated evidence and result manifest: [research note](docs/RESEARCH_NOTE.md)

Resolution versus tracking-area sensitivity: [scenario benchmark](docs/RESOLUTION_AREA_SCENARIOS.md)

Mixed-resolution accuracy/update-rate trade-off: [Pareto benchmark](docs/MIXED_RATE_PARETO.md)

Camera-specification rerun: [OV5640 and OV9281 Pareto benchmark](docs/SENSOR_MODE_PARETO.md)

OV9281 confidence intervals and deployment trade-offs: [mixed-rate decision analysis](docs/OV9281_TRADEOFF_ANALYSIS.md)

OV5640/OV9281 purchasing trade-off: [mixed-sensor cost-benefit analysis](docs/MIXED_SENSOR_COST_BENEFIT.md)

Asynchronous EKF versus synchronized DLT tracking: [matched algorithm comparison](docs/TRACKING_ALGORITHM_COMPARISON.md)

Anonymous markers, clutter, occlusion, reflections, and identity continuity: [Stage-B multi-marker benchmark](docs/ANONYMOUS_MULTIMARKER_BENCHMARK.md)

Short paper draft: [asynchronous mixed-rate tracking](docs/SHORT_PAPER_ASYNC_MIXED_RATE_TRACKING.md)

# Setup Guide
1. Install opencv with SFM and CUDA by following the README guide in `opencv_build/` directory. (Non SFM opencv support will be implemented later. you might not need to do this step anymore)
2. Go wild, nothing is implemented properly yet. everything is in the sandbox.
