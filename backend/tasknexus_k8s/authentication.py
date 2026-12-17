from __future__ import annotations

from rest_framework.authentication import BaseAuthentication
from users.authentication import PersonalAccessTokenAuthentication


class OptionalPersonalAccessTokenAuthentication(BaseAuthentication):
    def authenticate(self, request):
        header = str(request.META.get("HTTP_AUTHORIZATION") or "").strip()
        parts = header.split()
        if len(parts) == 2 and parts[0] == "Bearer" and parts[1].startswith("tnpat_"):
            return PersonalAccessTokenAuthentication().authenticate(request)
        return None
