from datetime import timedelta

from django.test import TestCase

from time_utils.utils import now

from .cleanup import execute_audit_logs, preview_audit_logs
from .models import K8sAuditLog


class K8sCleanupTests(TestCase):
    def test_audit_logs_cleanup(self):
        old_time = now() - timedelta(days=100)
        old_log = K8sAuditLog.objects.create(action="rollout_restart", namespace="default")
        K8sAuditLog.objects.filter(id=old_log.id).update(created_at=old_time)
        recent_log = K8sAuditLog.objects.create(action="scale", namespace="default")

        self.assertEqual(preview_audit_logs(90, 0, 100).deleted_count, 1)
        self.assertEqual(execute_audit_logs(90, 0, 50, 100).deleted_count, 1)
        self.assertFalse(K8sAuditLog.objects.filter(id=old_log.id).exists())
        self.assertTrue(K8sAuditLog.objects.filter(id=recent_log.id).exists())
