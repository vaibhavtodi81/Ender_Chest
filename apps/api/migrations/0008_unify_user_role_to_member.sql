UPDATE user_accounts SET role = 'MEMBER', updated_at = now() WHERE role = 'USER';
