import cv2
import numpy as np
from queue import Full, Empty
from .params import CameraParamsManager, IntrinsicParams, ProcessFlags
from typing import List, Optional, Tuple
import multiprocessing
from multiprocessing import Process, Queue, Event
from multiprocessing.managers import SyncManager
from dataclasses import dataclass
import time

@dataclass
class Point2D:
    x: float
    y: float
    
    @classmethod
    def to_ndarray(cls, points: List['Point2D']) -> np.ndarray:
        return np.array([[point.x, point.y] for point in points], dtype=np.float32)

@dataclass
class Point3D:
    x: float
    y: float
    z: float
    track_id: Optional[int] = None
    confidence: float = 1.0
    velocity: Optional[np.ndarray] = None
    observed: bool = True

class PointDetector:
    def __init__(self, camera_id: int, manager: SyncManager = None, flags: ProcessFlags = ProcessFlags()):
        self.camera_id = camera_id
        self.morph_kernel = np.array([[0, 1, 0],[1, 1, 1],[0, 1, 0]], np.uint8)
        self.point_kernel = np.array([
            [-2, -1, -1, -1, -2],
            [-1,  1,  3,  1, -1],
            [-1,  3,  4,  3, -1],
            [-1,  1,  3,  1, -1],
            [-2, -1, -1, -1, -2],
        ], dtype=np.float32)

        # Queue structure:
        # input_queue: (timestamp, camera_id, IntrinsicParams, ExtrinsicParams, frame)
        # output_queue: (timestamp, camera_id, IntrinsicParams, ExtrinsicParams, points, processed_frame)
        # viz_queue: same as output_queue but non-blocking
        # These are latency-bounded streaming queues, not archival buffers. A
        # large FIFO silently turns overload into seconds of stale tracking.
        self.input_queue = Queue(maxsize=3)
        self.output_queue = Queue(maxsize=3)
        self.viz_queue = Queue(maxsize=3)

        # TODO: Move output queue to world reconstructor
        # TODO: Move viz queue to collector
        # Instead of having queue for each component, have a single queue for each type of data
        # and have a single component responsible for routing data to the correct destination


        self._running = Event()
        self.track_process = None  # Initialize to None, will create when starting
        
        # Initialize timing stats with shared memory
        if manager is None:

            self.timing_stats = {}
        else:
            self.timing_stats = manager.dict({
                'undistort': manager.list(),
                'point_detection': manager.list(),
                'total_processing': manager.list()
            })

        self.max_stats_samples = 100  # Keep last 100 samples

        self.flags = flags  # Store the shared flags instance

    def _update_timing(self, category: str, duration: float):
        """Update timing statistics for a category"""
        stats_list = self.timing_stats[category]
        stats_list.append(duration)
        if len(stats_list) > self.max_stats_samples:
            stats_list.pop(0)
        self.timing_stats[category] = stats_list  # Update the shared dict
    
    def get_timing_stats(self):
        """Get average timing statistics"""
        stats = {}
        for category, times in self.timing_stats.items():
            if times:
                times_list = list(times)  # Convert to regular list for calculations
                if times_list:
                    stats[category] = {
                        'avg': sum(times_list) / len(times_list) * 1000,  # Convert to ms
                        'min': min(times_list) * 1000,
                        'max': max(times_list) * 1000
                    }
        return stats

    def start(self):
        """Start point detection process"""
        if self.track_process is not None:
            # If process exists but is not alive, clean it up
            if not self.track_process.is_alive():
                self.track_process.join()
            else:
                print(f"PointDetector {self.camera_id} is already running")
                return
                
        # Create new process
        self._running.set()
        self.track_process = Process(target=self._detect_loop)
        self.track_process.start()
    
    def stop(self):
        """Stop point detection process"""
        self._running.clear()
        
        if self.track_process is not None:
            self.track_process.join()
            self.track_process = None  # Clear the process reference

    def _detect_loop(self):
        """Continuously detect points in frames"""
        last_ts = 0
        while self._running.is_set():
            try:
                # Get input data
                ts, cam_id, intrinsic, extrinsic, frame, frame_number = self.input_queue.get(timeout=0.1)
                
                # Skip if this frame is older than our last processed frame
                if ts < last_ts:
                    continue
                    
                last_ts = ts

                # Detect points using the provided camera parameters
                points, confidences, processed_frame = self.detect_points(frame, intrinsic)
                
                # Create output data bundle
                output_data = (ts, cam_id, intrinsic, extrinsic, points, confidences, processed_frame, frame_number)
                
                try:
                    # Clear old frames from output queue
                    while True:
                        try:
                            self.output_queue.get_nowait()
                        except Empty:
                            break
                    # Send to processing pipeline
                    self.output_queue.put(output_data, timeout=0.1)
                except Full:
                    print(f"PointDetector {self.camera_id} output queue full")
                    
                # Clear old frames from viz queue before adding new one
                try:
                    self.viz_queue.put(output_data, block=False)
                except Full:
                    print(f"PointDetector {self.camera_id} viz queue full")
                    # If viz queue is full, that's okay - just skip
                    pass
            except Empty:
                pass

    def detect_points(self, frame: np.ndarray, intrinsic: IntrinsicParams) -> Tuple[np.ndarray, np.ndarray, np.ndarray]:
        """Detect IR LED points in frame"""
        process_start = time.time()
        
        # Detect on the raw image, then undistort only the handful of centroid
        # coordinates. Full-frame cv2.undistort dominated latency and performs
        # hundreds of thousands of unnecessary pixel mappings per camera.
        undistort_start = time.time()
        detect_start = time.time()
        gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)

        # Process image to find points
        filtered = cv2.filter2D(gray, -1, self.point_kernel)

        binary = cv2.threshold(filtered, 255*0.8, 255, cv2.THRESH_BINARY)[1]
        morph = cv2.erode(binary, self.morph_kernel, iterations=1)

        contours, _ = cv2.findContours(morph, cv2.RETR_TREE, cv2.CHAIN_APPROX_SIMPLE)
        if len(contours) == 0:
            # ponytail: fixed 0.8 cut can come up empty on gain/exposure drift;
            # one Otsu retry keeps detection alive instead of silently dropping
            # the frame. Replace with a proper adaptive scheme if scenes demand.
            _, binary = cv2.threshold(filtered, 0, 255,
                                      cv2.THRESH_BINARY + cv2.THRESH_OTSU)
            morph = cv2.erode(binary, self.morph_kernel, iterations=1)
            contours, _ = cv2.findContours(morph, cv2.RETR_TREE, cv2.CHAIN_APPROX_SIMPLE)

        # Process contours to find points
        points = []
        confidences = []
        for contour in contours:
            M = cv2.moments(contour)
            if M["m00"] != 0:
                cx = float(M["m10"] / M["m00"])
                cy = float(M["m01"] / M["m00"])
                area = cv2.contourArea(contour)
                confidence = max(0.0, 1.0 - area / 1000)
                points.append([cx, cy])
                confidences.append(confidence)
        
        if points:
            points_array = np.asarray(points, dtype=np.float32).reshape(-1, 1, 2)
            points = cv2.undistortPoints(
                points_array,
                intrinsic.matrix,
                intrinsic.distortion,
                P=intrinsic.matrix,
            ).reshape(-1, 2)
        else:
            points = np.empty((0, 2), dtype=np.float32)
        process_end = time.time()
        if self.flags.get_flag('timing_enabled'):
            self._update_timing('undistort', process_end - undistort_start)
            self._update_timing('point_detection', process_end - detect_start)
            self._update_timing('total_processing', process_end - process_start)
        
        return points, np.asarray(confidences), morph
